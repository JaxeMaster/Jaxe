//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! File-backed BCPack and large plain zlib requests can reuse previously
//! decoded bytes across runs ([`store`]). Misses take the usual decode path.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::ops::{Deref, DerefMut};
use std::os::windows::fs::FileExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use jaxe_formats::bcpack::{self, Tables};
use jaxe_gpu::mips::Destination;

mod destinations;
mod stats;
mod store;
mod streaming;

use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    tracing::debug!(path = name, iid = iid_text(iid), "dstorage: file opened");
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let id = store::FileId::of(&name, &file);
    let file = Instance::create(
        Object::new("dstorage file", &FILE_VTABLE),
        File {
            radio_ui: crate::radio::logos::matches(&name, &file),
            file,
            id,
            readers: OnceLock::new(),
        },
    );
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let entries = (0..capacity).map(|_| StatusEntry::new()).collect();
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray { entries },
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    let class = lane.class;
    let stage = lane.stage.clone();
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(
            Object::new("dstorage queue", &QUEUE_VTABLE),
            Queue {
                id,
                class,
                stage,
                publish: Mutex::new(()),
            },
        ),
    )
}

fn staging_override() -> Option<u64> {
    static BYTES: OnceLock<Option<u64>> = OnceLock::new();
    *BYTES.get_or_init(|| {
        std::env::var("JAXE_DSTORAGE_STAGING_MB")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|mb| mb.clamp(16, 512) << 20)
    })
}

/// RAM-aware default DirectStorage staging floor (ported from a fork of this layer, GPL-3.0-or-later):
/// `128 MiB` on hosts with `> 20 GiB` physical RAM, `64 MiB` on `<= 20 GiB` (e.g. 16 GiB PCs),
/// still respecting `JAXE_DSTORAGE_STAGING_MB` and never below what the title requests.
fn default_staging_floor() -> u64 {
    static FLOOR: OnceLock<u64> = OnceLock::new();
    *FLOOR.get_or_init(|| {
        unsafe extern "system" {
            fn GetPhysicallyInstalledSystemMemory(total_memory_in_kilobytes: *mut u64) -> i32;
        }
        let mut kib = 0u64;
        // SAFETY: writes one u64 to local stack variable.
        let ok = unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0;
        if !ok || kib > 20 * 1024 * 1024 {
            128 << 20
        } else {
            64 << 20
        }
    })
}

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    let effective =
        staging_override().unwrap_or_else(|| u64::from(size).max(default_staging_floor()));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = effective;
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    radio_ui: bool,
    file: std::fs::File,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
    // Independent synchronous file objects, retained only for this archive's lifetime.
    readers: OnceLock<Box<[OnceLock<Option<std::fs::File>>]>>,
}

thread_local! {
    static READER_SLOT: Cell<usize> = const { Cell::new(0) };
}

impl File {
    // As in skuza-oss/vodka 24c529af, reopen the handle, never the virtual
    // path. A duplicated handle would still serialize synchronous reads.
    fn reader(&self, slot: usize) -> &std::fs::File {
        if slot == 0 {
            return &self.file;
        }
        let readers = self
            .readers
            .get_or_init(|| (1..workers()).map(|_| OnceLock::new()).collect());
        readers
            .get(slot - 1)
            .and_then(|cell| cell.get_or_init(|| self.reopen(0)).as_ref())
            .unwrap_or(&self.file)
    }

    fn reopen(&self, flags: u32) -> Option<std::fs::File> {
        use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, ReOpenFile};
        // SAFETY: the retained archive owns the original handle for this call.
        let handle =
            unsafe { ReOpenFile(self.file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, flags) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            tracing::debug!(error = %std::io::Error::last_os_error(), "dstorage: sharing archive handle");
            return None;
        }
        // SAFETY: ReOpenFile returned an independent, newly owned handle.
        Some(unsafe { std::fs::File::from_raw_handle(handle) })
    }
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[StatusEntry]>,
}

struct StatusEntry {
    result: AtomicI32,
    // Nonzero until the first title query. Low two bits encode class + 1,
    // bit 2 marks a batch with BCpack texture decoding.
    demand: AtomicU64,
}

impl StatusEntry {
    fn new() -> Self {
        Self {
            result: AtomicI32::new(S_OK),
            demand: AtomicU64::new(0),
        }
    }

    fn now_us() -> u64 {
        static EPOCH: OnceLock<Stamp> = OnceLock::new();
        EPOCH.get_or_init(Stamp::now).elapsed().as_micros() as u64
    }

    fn enqueue(&self, class: usize) {
        self.result.store(E_PENDING, Ordering::Release);
        self.demand.store(
            (Self::now_us() << 3) | (class as u64 + 1),
            Ordering::Release,
        );
    }

    fn mark_texture(&self) {
        let _ = self
            .demand
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |token| {
                (token != 0).then_some(token | 4)
            });
    }

    fn poll(&self) -> HRESULT {
        let mut token = self.demand.load(Ordering::Acquire);
        let result = self.result.load(Ordering::Acquire);
        while token != 0 {
            match self
                .demand
                .compare_exchange(token, 0, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => {
                    let age = Self::now_us().saturating_sub(token >> 3);
                    stats::first_poll(
                        (token as usize & 3) - 1,
                        age,
                        result == E_PENDING,
                        token & 4 != 0,
                    );
                    break;
                }
                Err(updated) if updated == token | 4 => token = updated,
                Err(_) => break,
            }
        }
        result
    }
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    let entries = &unsafe { &*this }.state.entries;
    entries
        .get(index as usize)
        .map_or(E_INVALIDARG, StatusEntry::poll)
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    status_result(this, index) != E_PENDING
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    // Submit, automatic capacity flush and close serialize per queue. No
    // worker takes this mutex and no publisher waits while holding Stage.
    publish: Mutex<()>,
    stage: Option<std::sync::Arc<Mutex<Stage>>>,
    id: u64,
    class: usize,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    streaming: streaming::Policy,
    // Reserve an entire batch in one step. The queue gate linearizes
    // submissions on a lane, independent lanes may finish preparing in parallel.
    sequence: std::sync::Arc<AtomicU64>,
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const COST: [u64; 3] = [100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;

struct Lanes {
    realtime_fifo: bool,
    poll_skips: u8,
    urgent_textures: bool,
    urgent_passes: u8,
    decoding: usize,
    decode_limit: usize,
    lanes: HashMap<u64, Lane>,
    destinations: destinations::Destinations,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: std::sync::Arc<AtomicU64>,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// Allow another lane of the same class to use no staging while blocked.
    skip_blocked: bool,
    /// Updated under the lane lock on either side of Condvar::wait.
    sleepers: usize,
    completion_waiters: usize,
    #[cfg(feature = "bench")]
    wake_counts: [u64; 4],
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; 3],
    now: u64,
    lane_now: [u64; 3],
}

// Enqueue holds only its own stage. The queue gate serializes publication,
// close and credit refill. No stage is held while waiting for the scheduler.
#[derive(Default)]
struct Stage {
    commands: Vec<Command>,
    // Own each range from enqueue to completion or cancellation. A submit
    // moves commands, never the index. Only unstaged queues use Lanes' index.
    destinations: destinations::Destinations,
    credits: usize,
    texture_batch: bool,
    closed: bool,
}

// SAFETY: identical ownership to Lane::unsubmitted. Requests retain their
// file/status objects and the lane lock serializes transfer to the workers.
unsafe impl Send for Stage {}

impl Stage {
    fn push(&mut self, command: Command) -> Result<(), Command> {
        if self.closed {
            return Ok(());
        }
        if self.credits == 0 {
            return Err(command);
        }
        self.credits -= 1;
        match &command {
            Command::Read(r, _) => {
                self.destinations.add(r.address_destination());
                self.texture_batch |= r.options & BCPACK != 0;
            }
            Command::Status(status) if std::mem::take(&mut self.texture_batch) => {
                status.entry().mark_texture();
            }
            _ => {}
        }
        self.commands.push(command);
        Ok(())
    }
}

fn staging_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| jaxe_core::config::stream_option("JAXE_STORAGE_LANES"))
}

#[derive(Default)]
struct Ordered {
    reads: VecDeque<(u64, QueuedRequest, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
}

/// A queue's requests in the scheduler.
struct Lane {
    // Keep high and realtime in the same weighted class, but distinguish
    // priority 2 for ordering within the realtime group.
    realtime: bool,
    stage: Option<std::sync::Arc<Mutex<Stage>>>,
    class: usize,
    // A batch can span multiple submits. Only a status ends it.
    texture_batch: bool,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, QueuedRequest, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
    closed: bool,
}

// SAFETY: requests point into title memory and our own objects; file sources
// and status arrays count their references atomically, and title buffers stay
// valid until the title has seen them complete.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    request: QueuedRequest,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    queued: Stamp,
    class: usize,
    backlog: usize,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: OnceLock<usize> = OnceLock::new();
    let scheduler = SCHEDULER
        .get_or_init(|| {
            let sequence = std::sync::Arc::new(AtomicU64::new(0));
            let streaming = streaming::Policy::detect();
            Some(Scheduler {
                streaming,
                sequence: sequence.clone(),
                lanes: Mutex::new(Lanes {
                    realtime_fifo: streaming.fifo,
                    urgent_textures: jaxe_core::config::driving().reads,
                    urgent_passes: 0,
                    poll_skips: 0,
                    lanes: HashMap::new(),
                    destinations: Default::default(),
                    next_id: 0,
                    next_seq: sequence,
                    staged: 0,
                    decoding: 0,
                    decode_limit: if std::env::var("JAXE_ADAPTIVE_DECODE").as_deref() == Ok("0")
                        || workers() < 4
                    {
                        usize::MAX
                    } else {
                        workers().div_ceil(2)
                    },
                    staging: staging_override().unwrap_or(STAGING),
                    starved: false,
                    skip_blocked: std::env::var("JAXE_DSTORAGE_BYPASS").as_deref() != Ok("0"),
                    sleepers: 0,
                    completion_waiters: 0,
                    #[cfg(feature = "bench")]
                    wake_counts: [0; 4],
                    clock: [0; 3],
                    now: 0,
                    lane_now: [0; 3],
                }),
                work: Condvar::new(),
                finished: Condvar::new(),
            })
        })
        .as_ref()?;
    let started = STARTED.get_or_init(|| {
        let mut started = 0;
        for _ in 0..workers() {
            // Reserve slot zero for the first successful spawn, even if an
            // earlier attempt failed. It owns the early priority boost.
            let reader = started;
            match std::thread::Builder::new()
                .name(format!("dstorage {reader}"))
                .spawn(move || work(scheduler, reader))
            {
                Ok(_) => started += 1,
                Err(error) => tracing::warn!(%error, "dstorage: worker did not start"),
            }
        }
        tracing::info!(workers = started, "dstorage: workers");
        #[cfg(feature = "diagnostics")]
        jaxe_gpu::on_report(stats::report);
        started
    });
    (*started != 0).then_some(scheduler)
}

impl Scheduler {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Publish exactly the newly available reads under the same lock as
    // worker registration. A status may complete here without any read.
    fn publish(&self, mut lanes: MutexGuard<'_, Lanes>, id: u64, timing: Option<(Stamp, Stamp)>) {
        let reads = lanes.submit(id);
        self.wake(lanes, reads, timing);
    }

    fn staged(&self, queue: &Queue, timed: bool) {
        let _turn = queue.publish.lock().unwrap_or_else(|e| e.into_inner());
        let Some(local) = &queue.stage else { return };
        let mut commands = {
            let mut stage = local.lock().unwrap_or_else(|e| e.into_inner());
            if stage.closed || stage.commands.is_empty() {
                return;
            }
            std::mem::take(&mut stage.commands)
        };
        // Credits and destination ranges stay charged while detached. Only
        // this queue's publisher may refill credits or cancel the batch.
        let now = Stamp::now();
        let mut batch = Ordered::default();
        let base = self
            .sequence
            .fetch_add(commands.len() as u64, Ordering::Relaxed);
        for (i, command) in commands.drain(..).enumerate() {
            let seq = base + i as u64;
            match command {
                Command::Read(r, into) => batch.reads.push_back((seq, r, now, into)),
                Command::Status(mut status) => {
                    status.submitted = now;
                    batch.statuses.push_back((seq, status));
                }
            }
        }
        let started = Stamp::now();
        let mut lanes = self.lock();
        let acquired = Stamp::now();
        let reads = lanes.publish_ordered(queue.id, &mut batch);
        self.wake(lanes, reads, timed.then_some((started, acquired)));
        let mut stage = local.lock().unwrap_or_else(|e| e.into_inner());
        if stage.commands.is_empty() && stage.commands.capacity() < commands.capacity() {
            std::mem::swap(&mut stage.commands, &mut commands);
        }
    }

    fn wake(&self, mut lanes: MutexGuard<'_, Lanes>, reads: usize, timing: Option<(Stamp, Stamp)>) {
        #[cfg(not(feature = "bench"))]
        let _ = &mut lanes;
        let wake = reads.min(lanes.sleepers);
        let all = wake == lanes.sleepers;
        #[cfg(feature = "bench")]
        {
            lanes.wake_counts[0] += 1;
            lanes.wake_counts[1] += reads as u64;
            lanes.wake_counts[2] += lanes.sleepers as u64;
            lanes.wake_counts[3] += wake as u64;
        }
        #[cfg(feature = "bench")]
        let counts = (lanes.wake_counts[0] >= 1024).then(|| std::mem::take(&mut lanes.wake_counts));
        // A waiter checks the predicate and registers under the same lock.
        // No thread needs to wake up just to block on our logging or tracing.
        drop(lanes);
        if let Some((started, acquired)) = timing {
            stats::submit_timing(acquired - started, acquired.elapsed());
        }
        if wake != 0 && all {
            self.work.notify_all();
        } else {
            for _ in 0..wake {
                self.work.notify_one();
            }
        }
        if stats::report_due() {
            stats::report_waits();
        }
        #[cfg(feature = "bench")]
        if let Some([submits, reads, sleepers, requested]) = counts {
            tracing::info!(
                submits,
                reads,
                sleepers,
                requested,
                "dstorage: worker wake requests"
            );
        }
    }

    fn wait_completion<'a>(&self, mut lanes: MutexGuard<'a, Lanes>) -> MutexGuard<'a, Lanes> {
        lanes.completion_waiters += 1;
        let mut lanes = self.finished.wait(lanes).unwrap_or_else(|e| e.into_inner());
        lanes.completion_waiters -= 1;
        lanes
    }
}

/// Keeps eligible requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// Fixed priority overrides also turn off automatic boosts.
fn priority() -> (i32, bool) {
    static PRIORITY: OnceLock<(i32, bool)> = OnceLock::new();
    *PRIORITY.get_or_init(|| {
        let asked = std::env::var("JAXE_DSTORAGE_PRIORITY").ok();
        let base = priority_from(asked.as_deref());
        let adaptive = asked.as_deref().is_none_or(|s| s.trim() == "auto");
        tracing::info!(base, adaptive, "dstorage: worker priority");
        (base, adaptive)
    })
}

/// A Win32 thread priority from the switch's text: -2 (below normal) to 2 (above normal).
fn priority_from(asked: Option<&str>) -> i32 {
    let Some(text) = asked else { return -1 };
    match text.trim() {
        "below" | "below normal" | "below_normal" => -1,
        "normal" => 0,
        "above" | "above normal" | "above_normal" => 1,
        "high" => 2,
        other => match other.parse::<i32>() {
            Ok(n) => n.clamp(-2, 2),
            Err(_) => -1,
        },
    }
}

/// The priority as the Win32 constant.
#[cfg(windows)]
fn priority_constant(priority: i32) -> i32 {
    match priority {
        -2 => windows_sys::Win32::System::Threading::THREAD_PRIORITY_IDLE,
        -1 => windows_sys::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL,
        0 => windows_sys::Win32::System::Threading::THREAD_PRIORITY_NORMAL,
        1 => windows_sys::Win32::System::Threading::THREAD_PRIORITY_ABOVE_NORMAL,
        _ => windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
    }
}

/// How many workers unpack where they share the frame's processors: a
/// quarter of them, 2 at least and 8 at most.
///
/// One cache serves all the cores, so there is no half of them the frame is
/// not on for the workers to take. When the camera turns the title asks for
/// the textures of what comes into view, hundreds of requests a second, and
/// every worker decodes at once, each taking the write watch's lock for the
/// pages it writes, as the threads a frame waits for do; with as many workers
/// as processors one of them loses its processor with the lock held. A
/// quarter of them measured 28 -> 20 % of the frames over 60 ms in their
/// swings, at the cost of throughput while the camera turns.
fn shared_workers(processors: usize) -> usize {
    (processors / 4).clamp(2, 8).min(processors.max(1))
}

/// The installed physical memory in GiB.
#[cfg(windows)]
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is the struct size and Windows fills the buffer.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.ullTotalPhys >> 30)
}

#[cfg(not(windows))]
fn total_ram_gib() -> Option<u64> {
    None
}

/// Physical-RAM worker tiers: the workers share the memory with the host's
/// concurrent D3D12 pipeline compilation (~400-600 MiB working set per
/// compile worker) and the DirectStorage staging. Bounding the default
/// decompression workers by installed RAM (4 at <=16 GiB, 6 at <=24, 12 at
/// <=32, 16 at <=64, 24 above, 8 if unknown) keeps thread and allocator
/// pressure off a high-core-count PC. An explicit `JAXE_DSTORAGE_WORKERS`
/// stays uncapped by RAM.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        Some(gb) if gb <= 32 => 12,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

/// On small CPUs the storage workers share processors with recording and
/// shader compilation. Leave the majority available for those tasks.
/// Through 16 logical processors keep the shared budget, even with ample
/// RAM. Larger hosts keep their existing RAM tiers.
fn dstorage_workers_for(ram_gib: Option<u64>, parallelism: usize) -> usize {
    let budget = if parallelism <= 16 {
        shared_workers(parallelism)
    } else {
        parallelism
    };
    budget.min(memory_cap(ram_gib))
}

/// The number of unpack workers (`JAXE_DSTORAGE_WORKERS`): `auto` for a
/// quarter of the processors, a number for that many, otherwise the
/// RAM-capped baseline.
fn workers() -> usize {
    static WORKERS: OnceLock<usize> = OnceLock::new();
    *WORKERS.get_or_init(|| {
        let all = jaxe_gpu::work::visible_processors().unwrap_or(4);
        let asked = std::env::var("JAXE_DSTORAGE_WORKERS").ok();
        let launcher = std::env::var("JAXE_DSTORAGE_AUTO_WORKERS").ok();
        let baseline = dstorage_workers_for(total_ram_gib(), all);
        let requested = streaming::worker_override(all, asked.as_deref(), launcher.as_deref());
        let workers = workers_from(requested, all, baseline);
        tracing::info!(
            workers,
            all,
            baseline,
            asked = asked.as_deref(),
            "dstorage: workers (JAXE_DSTORAGE_WORKERS; auto: a quarter of the processors)"
        );
        workers
    })
}

/// [`workers`] from the switch's value, the processor count and the
/// baseline used when unset or not a positive number.
fn workers_from(value: Option<&str>, all: usize, baseline: usize) -> usize {
    match value.map(str::trim) {
        Some("auto") => shared_workers(all),
        Some(value) => match value.parse::<i64>() {
            Ok(n) if n > 0 => n.min(64) as usize,
            _ => baseline,
        },
        None => baseline,
    }
}

// Queue-age thresholds adapted from skuza-oss/vodka 19c68e65. Keep the
// boost local to storage, with one leading worker on shared CPUs and two
// on larger hosts. Never change queue order or boost an explicitly pinned pool.
fn read_priority(base: i32, adaptive: bool, class: usize, backlog: usize, age: Duration) -> i32 {
    if !adaptive {
        base
    } else if age >= Duration::from_millis(if class >= 2 { 10 } else { 30 }) {
        1
    } else if backlog >= 8 || age >= Duration::from_millis(4) {
        0
    } else {
        base
    }
}

fn set_priority(priority: i32) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
    // SAFETY: the pseudo-handle is for the calling storage worker.
    if unsafe { SetThreadPriority(GetCurrentThread(), priority_constant(priority)) } == 0 {
        static WARN: std::sync::Once = std::sync::Once::new();
        let error = std::io::Error::last_os_error();
        WARN.call_once(|| tracing::warn!(%error, "dstorage: setting worker priority failed"));
    }
}

static REALTIME_STARTS: AtomicU64 = AtomicU64::new(0);
static POLL_PASSES: AtomicU64 = AtomicU64::new(0);
static EARLY_BOOSTS: AtomicU64 = AtomicU64::new(0);

fn work(scheduler: &'static Scheduler, reader: usize) {
    if std::env::var("JAXE_DSTORAGE_PARALLEL_READS").as_deref() != Ok("0") {
        READER_SLOT.set(reader);
    }
    let (base, adaptive) = priority();
    let policy = scheduler.streaming;
    set_priority(base);
    let sample = jaxe_gpu::overlay::hardware_log();
    let frame_trace = jaxe_gpu::frame_trace::enabled();
    let mut lanes = scheduler.lock();
    loop {
        let Some(mut job) = lanes.start() else {
            lanes.sleepers += 1;
            lanes = scheduler
                .work
                .wait(lanes)
                .unwrap_or_else(|e| e.into_inner());
            lanes.sleepers -= 1;
            continue;
        };
        drop(lanes);
        stats::started(job.queued);
        let queued = job.queued.elapsed();
        if sample {
            stats::slow::begin();
        }
        let decision = policy.read(reader, job.class, queued);
        let pressure = decision.cooperate.then(jaxe_gpu::work::late_read);
        let ordinary = read_priority(
            base,
            adaptive && reader < policy.leaders,
            job.class,
            job.backlog,
            queued,
        );
        let active = if decision.boost && ordinary < 1 {
            EARLY_BOOSTS.fetch_add(1, Ordering::Relaxed);
            1
        } else {
            ordinary
        };
        if active != base {
            set_priority(active);
        }
        let started = frame_trace.then(std::time::Instant::now);
        let result = execute(&job.request, job.into.as_ref());
        drop(pressure);
        if active != base {
            set_priority(base);
        }
        // A read into a mip handle's transient buffer: its bytes are in
        // (or failed), and the buffer it completes is detiled and its copy
        // queued here, before the status entry after it is written
        // (`Lanes::finish`): a view the title writes after the status never
        // names a level whose copy is not queued. Its hold on the buffer's
        // memory goes with it.
        if let Some(into) = job.into.take() {
            jaxe_gpu::mips::landed(into, result.is_ok());
        }
        if let Some(started) = started {
            let bytes = if result.is_ok() {
                job.request.destination_size
            } else {
                0
            };
            jaxe_gpu::frame_trace::storage(started.elapsed(), bytes);
        }
        let served = *result.as_ref().unwrap_or(&Served::Failed);
        if sample {
            stats::slow::finish(&job, queued, served);
        }
        stats::finished(&job.request, served);
        // Release the file handle before taking the scheduler lock and before
        // `Lanes::finish` publishes status completion.
        job.request.release_file();
        lanes = scheduler.lock();
        lanes.finish(&job, result.map(drop));
        let starved = std::mem::take(&mut lanes.starved);
        let completion = lanes.completion_waiters != 0;
        if starved || completion || stats::report_due() {
            drop(lanes);
            if starved {
                scheduler.work.notify_all();
            }
            if completion {
                scheduler.finished.notify_all();
            }
            if stats::report_due() {
                stats::report_waits();
            }
            lanes = scheduler.lock();
        }
    }
}

// Never hold back urgent work. A missed first check immediately revokes slack
// for this class. Require a sequence of completed texture batches to rearm.
static SLACK: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
fn observe_texture(class: usize, pending: bool) {
    if pending {
        SLACK[class].store(0, Ordering::Relaxed);
    } else {
        SLACK[class].fetch_add(1, Ordering::Relaxed);
    }
}

fn defer_decode(class: usize, slack: u32, backlog: usize, age: Duration) -> bool {
    class < 2 && slack >= 16 && backlog < 32 && age < Duration::from_millis(4)
}

impl Lanes {
    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes (or the selected
    /// realtime head with FIFO enabled), if the staging buffer
    /// has room for it (or nothing else holds any).
    fn start(&mut self) -> Option<Job> {
        // The class and lane tie-breaks are lexicographic. One traversal
        // gives the same order as selecting a class and then scanning again.
        let mut deferred = false;
        let mut oldest = None;
        let mut polled = None;
        let mut urgent = None;
        let selected = self
            .lanes
            .iter()
            .filter_map(|(&id, l)| {
                let &(seq, ref r, at, _) = l.reads.front()?;
                if self.decoding >= self.decode_limit
                    && r.options & BCPACK != 0
                    && defer_decode(
                        l.class,
                        SLACK[l.class].load(Ordering::Relaxed),
                        l.reads.len(),
                        at.elapsed(),
                    )
                {
                    deferred = true;
                    return None;
                }
                // A poll of the status following a texture read is an
                // observable consumer, unlike distance or queue priority.
                // Keep realtime FIFO's own ordering and never jump a fence.
                if self.urgent_textures
                    && self.urgent_passes < 2
                    && !l.realtime
                    && l.class == 2
                    && r.options & BCPACK != 0
                    && l.statuses.front().is_some_and(|(end, status)| {
                        *end > seq && status.entry().demand.load(Ordering::Acquire) == 0
                    })
                {
                    let key = (seq, id);
                    if urgent.is_none_or(|first| key < first) {
                        urgent = Some(key);
                    }
                }
                if self.realtime_fifo && l.realtime {
                    let key = (seq, id);
                    if oldest.is_none_or(|first| key < first) {
                        oldest = Some(key);
                    }
                    // A first poll consumes the demand token. An earlier
                    // status waiting on running reads cannot need this head.
                    if self.poll_skips < 3
                        && polled.is_none_or(|first| key < first)
                        && l.statuses.front().is_some_and(|(end, status)| {
                            *end > seq && status.entry().demand.load(Ordering::Acquire) == 0
                        })
                    {
                        polled = Some(key);
                    }
                    return None;
                }
                Some((self.clock[l.class], l.class, l.clock, seq, id))
            })
            .min();
        if deferred {
            // At least half the workers are still running. Their next completion
            // wakes sleepers and retries the predicate, including after a miss.
            self.starved = true;
            jaxe_gpu::work::deferred_decode();
        }
        // Compete against other classes and high-priority lanes with the
        // chosen head's own clock, never a later lane's unused credit.
        let realtime = polled.or(oldest).map(|(seq, id)| {
            let lane = &self.lanes[&id];
            (self.clock[lane.class], lane.class, lane.clock, seq, id)
        });
        let (_, class, _, _, mut id) = selected.into_iter().chain(realtime).min()?;
        // Preserve the byte-weighted class choice. Only spend a pass if
        // the preferred head fits now. After two, service the normal turn.
        let normal = id;
        if class == 2 && !self.lanes[&id].realtime
            && let Some((_, preferred)) = urgent
        {
            let bytes = staging_bytes(&self.lanes[&preferred].reads.front()?.1);
            if self.staged == 0 || self.staged + bytes <= self.staging {
                id = preferred;
            }
        }
        let mut staging = staging_bytes(&self.lanes.get(&id)?.reads.front()?.1);
        if self.staged > 0 && self.staged + staging > self.staging {
            self.starved = true;
            stats::refused();
            // Only inspect other lane heads. Never take the blocked read's
            // space, jump a status in its lane, or advance another class.
            let next = if self.skip_blocked {
                self.lanes
                    .iter()
                    .filter_map(|(&other, lane)| {
                        if lane.class != class {
                            return None;
                        }
                        let (seq, request, ..) = lane.reads.front()?;
                        (staging_bytes(request) == 0).then_some((lane.clock, *seq, other))
                    })
                    .min()
            } else {
                None
            };
            stats::staging_blocked(next.is_some());
            id = next?.2;
            staging = 0;
        }
        let lane = self.lanes.get_mut(&id)?;
        let (seq, request, queued, into) = lane.reads.pop_front()?;
        if class == 2 {
            self.urgent_passes = if id != normal && urgent == Some((seq, id)) {
                self.urgent_passes + 1
            } else {
                0
            };
        }
        if self.realtime_fifo && lane.realtime {
            REALTIME_STARTS.fetch_add(1, Ordering::Relaxed);
            if oldest == Some((seq, id)) {
                self.poll_skips = 0;
            } else if polled == Some((seq, id)) {
                self.poll_skips += 1;
                POLL_PASSES.fetch_add(1, Ordering::Relaxed);
            }
        }
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        self.decoding += usize::from(request.options & BCPACK != 0);
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        // A bypass can leave an older lane clock behind.
        self.lane_now[class] = self.lane_now[class].max(lane.clock);
        lane.clock += size;
        Some(Job {
            lane: id,
            seq,
            request,
            into,
            staging,
            queued,
            class,
            backlog: lane.reads.len() + 1,
        })
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        self.decoding -= usize::from(job.request.options & BCPACK != 0);
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            if let Some(dest) = lane.running.remove(&job.seq) {
                if let Some(stage) = &lane.stage {
                    if dest.is_some() {
                        stage
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .destinations
                            .remove(dest);
                    }
                } else {
                    self.destinations.remove(dest);
                }
            }
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
    }

    fn start_batch(&mut self, id: u64) -> bool {
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return false;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return false;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        true
    }

    fn publish_ordered(&mut self, id: u64, batch: &mut Ordered) -> usize {
        if !self.start_batch(id) {
            return 0;
        }
        let lane = self.lanes.get_mut(&id).unwrap();
        let added = batch.reads.len();
        // A newly busy lane takes ownership of the prepared buffers in O(1).
        if lane.reads.is_empty() {
            std::mem::swap(&mut lane.reads, &mut batch.reads);
        } else {
            lane.reads.append(&mut batch.reads);
        }
        if lane.statuses.is_empty() {
            std::mem::swap(&mut lane.statuses, &mut batch.statuses);
        } else {
            lane.statuses.append(&mut batch.statuses);
        }
        lane.flush();
        stats::depth(self.lanes.values().map(|l| l.reads.len()).sum());
        added
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills).
    fn submit(&mut self, id: u64) -> usize {
        if !self.start_batch(id) {
            return 0;
        }
        let lane = self.lanes.get_mut(&id).unwrap();
        let now = Stamp::now();
        let before = lane.reads.len();
        if let Some(stage) = &lane.stage {
            let mut stage = stage.lock().unwrap_or_else(|e| e.into_inner());
            // Capacity stays charged during publication. While the scheduler
            // owns this batch, new enqueues can start the next one.
            if lane.unsubmitted.is_empty() {
                std::mem::swap(&mut lane.unsubmitted, &mut stage.commands);
            } else {
                lane.unsubmitted.append(&mut stage.commands);
            }
        }
        tracing::trace!(commands = lane.unsubmitted.len(), "dstorage: submit");
        for command in lane.unsubmitted.drain(..) {
            let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
            match command {
                Command::Read(request, into) => {
                    lane.reads.push_back((seq, request, now, into));
                }
                Command::Status(mut status) => {
                    status.submitted = now;
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        lane.flush();
        let added = lane.reads.len() - before;
        stats::depth(self.lanes.values().map(|l| l.reads.len()).sum());
        added
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            stage: staging_enabled().then(|| {
                std::sync::Arc::new(Mutex::new(Stage {
                    credits: usize::from(capacity).max(2) - 1,
                    ..Default::default()
                }))
            }),
            realtime: priority == 2,
            class: priority.clamp(-1, 1).wrapping_add(1) as usize,
            texture_batch: false,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
            closed: false,
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting
                .into_iter()
                .chain(self.running.first_key_value().map(|r| *r.0))
                .any(|s| s < seq)
            {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .result
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
        }
    }
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Raw reads go straight to their
/// destination, memory sources need none (as on the console).
fn staging_bytes(request: &Request) -> u64 {
    let buffered = request.options & (ZLIB | BCPACK) != 0;
    if buffered && request.options & MEMORY_SOURCE == 0 {
        u64::from(request.source_size)
    } else {
        0
    }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let Lanes {
        lanes: queues,
        destinations,
        ..
    } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    let mut stage = lane
        .stage
        .as_ref()
        .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()));
    let index = if let Some(local) = stage.as_mut() {
        local.closed = true;
        lane.unsubmitted.append(&mut local.commands);
        &mut local.destinations
    } else {
        destinations
    };
    // A worker can still own an overlapping destination while close waits.
    let mut dropped = Vec::new();
    for command in lane.unsubmitted.drain(..) {
        if let Command::Read(r, _) = command {
            index.remove(r.address_destination());
            dropped.push(r);
        }
    }
    for (_, r, _, _) in lane.reads.drain(..) {
        index.remove(r.address_destination());
        dropped.push(r);
    }
    drop(stage);
    lane.statuses.clear(); // releases their arrays
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler.wait_completion(lanes);
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
    drop(lanes);
    drop(dropped);
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0)
            .then_some((self.destination as usize, self.destination_size as usize))
    }

    /// Our file object for a file-backed request (`None` for memory sources,
    /// unsupported options that never dereference `source`, or null).
    fn file_source(&self) -> Option<*mut Instance<File>> {
        (self.options & !(ZLIB | BCPACK) == 0 && !self.source.is_null())
            .then(|| self.source.cast_mut().cast())
    }
}

/// A queued read request, holding a reference on its file source (if any) so
/// releasing an `IDStorageFile` after enqueueing cannot free it while the
/// request is still queued or running.
struct QueuedRequest {
    request: Request,
}

impl QueuedRequest {
    fn new(request: Request) -> Self {
        if let Some(file) = request.file_source() {
            add_ref_instance(file);
        }
        Self { request }
    }

    /// Releases the held file reference early (outside the scheduler lock and
    /// before status completion is published).
    fn release_file(&mut self) {
        if let Some(file) = self.request.file_source() {
            self.request.source = std::ptr::null();
            release(file);
        }
    }
}

impl Drop for QueuedRequest {
    fn drop(&mut self) {
        self.release_file();
    }
}

impl std::ops::Deref for QueuedRequest {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`jaxe_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    let lanes = scheduler.lock();
    lanes.destinations.meets(at, len)
        || staging_enabled()
            && lanes.lanes.values().any(|lane| {
                lane.stage.as_ref().is_some_and(|s| {
                    s.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .destinations
                        .meets(at, len)
                })
            })
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`jaxe_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`jaxe_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`jaxe_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed).
    Read(QueuedRequest, Option<Destination>),
    Status(Status),
}

/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn entry(&self) -> &StatusEntry {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state.entries[self.index as usize]
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    let into = request
        .address_destination()
        .map(|(at, len)| jaxe_gpu::mips::destination(at, len));
    queue(this, Command::Read(QueuedRequest::new(request), into));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(entries) = (unsafe { array.as_ref() }).map(|a| &a.state.entries) else {
        return;
    };
    let Some(entry) = entries.get(index as usize) else {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    };
    // SAFETY: the title holds the queue while calling EnqueueStatus.
    entry.enqueue(unsafe { &*this }.state.class);
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: the title owns the queue through Enqueue.
    if let Some(stage) = &unsafe { &*this }.state.stage {
        let mut pending = command;
        loop {
            let result = stage
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(pending);
            let Err(command) = result else { return };
            pending = command;
            let Some(scheduler) = scheduler() else { return };
            // SAFETY: same queue reference as above.
            let queue = &unsafe { &*this }.state;
            let id = queue.id;
            let turn = queue.publish.lock().unwrap_or_else(|e| e.into_inner());
            let lanes = scheduler.lock();
            let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
                return;
            };
            let mut local = stage.lock().unwrap_or_else(|e| e.into_inner());
            local.credits =
                (lane.capacity.max(2) - 1).saturating_sub(lane.entries() + local.commands.len());
            if local.credits != 0 {
                continue;
            }
            let flush = !local.commands.is_empty();
            drop(local);
            if flush {
                drop(lanes);
                drop(turn);
                scheduler.staged(queue, false);
                continue;
            }
            // A close must be free to cancel while we're asleep.
            drop(turn);
            drop(scheduler.wait_completion(lanes));
        }
    }
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            return; // closed: dropped (a status releases its array)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        // Full with commands the title has not submitted: nothing would
        // ever make room. They go now.
        if !lane.unsubmitted.is_empty() {
            scheduler.publish(lanes, id, None);
            lanes = scheduler.lock();
            continue;
        }
        lanes = scheduler.wait_completion(lanes);
    }
    let Lanes {
        lanes: queues,
        destinations,
        ..
    } = &mut *lanes;
    let Some(lane) = queues.get_mut(&id) else {
        return;
    };
    if let Command::Read(r, _) = &command {
        destinations.add(r.address_destination());
        lane.texture_batch |= r.options & BCPACK != 0;
    } else if let Command::Status(status) = &command
        && std::mem::take(&mut lane.texture_batch)
    {
        status.entry().mark_texture();
    }
    lane.unsubmitted.push(command);
}

extern "system" fn submit(this: QueueRef) {
    #[cfg(feature = "bench")]
    let _producer = jaxe_gpu::producer_trace::time(jaxe_gpu::producer_trace::Kind::StorageSubmit);
    let _zone = jaxe_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    // SAFETY: the title retains the queue for Submit.
    let queue = &unsafe { &*this }.state;
    if queue.stage.is_some() {
        scheduler.staged(queue, true);
        return;
    }
    let started = Stamp::now();
    let lanes = scheduler.lock();
    let acquired = Stamp::now();
    scheduler.publish(lanes, id, Some((started, acquired)));
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    let queue = &unsafe { &*this }.state;
    let _turn = queue.publish.lock().unwrap_or_else(|e| e.into_inner());
    close_lane(queue.id);
}

/// Says why a request failed; its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    tracing::warn!(
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        "dstorage: request failed: {why}"
    );
    hr
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served.
fn execute(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    #[cfg(feature = "bench")]
    let _producer = jaxe_gpu::producer_trace::time(jaxe_gpu::producer_trace::Kind::StorageRequest);
    let _zone = jaxe_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        // A file read into a title address is the kernel's write, and the
        // kernel does not fault into the GPU side's guard: a block guarded
        // again between `kernel_write_begins` and the read (the guard over all
        // the views of a page protects other views from other threads) made
        // the read fail with ERROR_INVALID_USER_BUFFER, and the title stops
        // at the failed request (runs amd-C and amd-C2, seconds after the
        // world's first frame). It is read beside and copied in: our copy
        // faults into the guard like the title's own writes.
        let bounce = options & MEMORY_SOURCE == 0;
        return stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                if !bounce {
                    return read_into(request, out).map(|()| size);
                }
                let mut data = ScratchBuf::take(&SCRATCH_A, size)?;
                read_into(request, &mut data)?;
                out.copy_from_slice(&data);
                Ok(size)
            })
        })
        .map(|()| Served::Plain)
        .map_err(|hr| fail(hr, "copying"));
    }
    let tables = if bc != 0 {
        Some(bcpack_tables()?)
    } else {
        None
    };
    // Cache hits use the same guarded destination path as a fresh decode.
    let wanted = store::wanted(request, file_id(request));
    let stored = wanted
        .as_ref()
        .and_then(|w| stats::timed(Phase::Store, || w.get()));
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = unpacked_source(request, bc)
                .and_then(|source| unpack(request, bc, tables, &source, &mut decoded))
                .ok();
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(Served::Stored);
    }
    let source = unpacked_source(request, bc)?;
    let mut kept = None;
    stats::timed(Phase::Write, || {
        into_destination(request, into, size, |out| {
            let n = unpack(request, bc, tables, &source, out)?;
            if let Some(wanted) = &wanted {
                kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
            }
            Ok(n)
        })
    })?;
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .id
        .as_ref()
}

/// Reusable worker-thread scratch buffers (ported from a fork of this layer, GPL-3.0-or-later)
/// so streamed requests avoid repeated multi-megabyte heap allocation/free churn.
const SCRATCH_RETAIN_CAP: usize = 8 << 20;

thread_local! {
    static SCRATCH_A: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    static SCRATCH_B: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

struct ScratchBuf {
    slot: &'static std::thread::LocalKey<Cell<Vec<u8>>>,
    buf: Vec<u8>,
}

impl ScratchBuf {
    fn take(
        slot: &'static std::thread::LocalKey<Cell<Vec<u8>>>,
        len: usize,
    ) -> Result<Self, HRESULT> {
        let mut buf = slot.with(Cell::take);
        let additional = len.saturating_sub(buf.len());
        if buf.try_reserve_exact(additional).is_err() {
            reclaim_scratch();
            buf.try_reserve_exact(additional)
                .map_err(|_| E_OUTOFMEMORY)?;
        }
        buf.resize(len, 0);
        Ok(Self { slot, buf })
    }

    fn truncate(&mut self, len: usize) {
        self.buf.truncate(len);
    }
}

impl Deref for ScratchBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.buf
    }
}

impl DerefMut for ScratchBuf {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.buf
    }
}

impl Drop for ScratchBuf {
    fn drop(&mut self) {
        let mut buf = std::mem::take(&mut self.buf);
        buf.clear();
        if buf.capacity() > SCRATCH_RETAIN_CAP {
            buf = Vec::new();
        }
        self.slot.with(|cell| cell.set(buf));
    }
}

enum SourceBuf {
    Borrowed(&'static [u8]),
    Scratch(ScratchBuf),
}

impl Deref for SourceBuf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            SourceBuf::Borrowed(s) => s,
            SourceBuf::Scratch(s) => s,
        }
    }
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated.
fn unpacked_source(request: &Request, bc: u8) -> Result<SourceBuf, HRESULT> {
    let source = read_source(request).map_err(|hr| fail(request, hr, "reading the source"))?;
    if bc != 0 && request.options & ZLIB != 0 {
        let mut packed = ScratchBuf::take(&SCRATCH_B, request.intermediate_size as usize)?;
        let n = inflate_source(request, &source, &mut packed)?;
        packed.truncate(n);
        return Ok(SourceBuf::Scratch(packed));
    }
    Ok(source)
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(
    request: &Request,
    bc: u8,
    tables: Option<&Tables>,
    source: &[u8],
    out: &mut [u8],
) -> Result<usize, HRESULT> {
    #[cfg(feature = "bench")]
    let _producer = jaxe_gpu::producer_trace::time(jaxe_gpu::producer_trace::Kind::Decode);
    match tables {
        Some(tables) => stats::timed(Phase::Unpack, || {
            if bc == 1 && jaxe_gpu::gpu_decode::bc1(source, out, tables) {
                Ok(())
            } else {
                bcpack::decode(bc, source, out, tables)
            }
        })
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        None => inflate_source(request, source, out),
    }
}

/// [`inflate`] of what was read for `request`. A stream that does not inflate
/// is read once more from the drive: Windows' file cache can hold a damaged
/// copy of a good file and give it to every read. The title stops at a failed
/// request. Adapted from larp #803 (gamingwithhomie, mihalij), after
/// recompdev/tequila #8 (faisalkindi); GPL-3.0-or-later.
fn inflate_source(request: &Request, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let hr = match inflate(source, out) {
        Ok(n) => return Ok(n),
        Err(hr) => hr,
    };
    let why = match read_uncached(request, source.len()) {
        // A shorter result would leave bytes of the first try behind it.
        Some(again) if inflate(&again, out) == Ok(out.len()) => {
            tracing::warn!(
                offset = request.offset,
                source_size = request.source_size,
                bytes_changed = again != source,
                "dstorage: a compressed read that failed was good at the second try; if this repeats, check the \
                 PC's memory and drive"
            );
            return Ok(out.len());
        }
        Some(again) if again == source => "zlib, and the drive holds the same bytes",
        _ => "zlib",
    };
    Err(fail(request, hr, why))
}

/// The `size` source bytes of a request, read past Windows' file cache; none
/// for a source in memory and where that read fails.
#[cold]
fn read_uncached(request: &Request, size: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;
    // Such a read starts, ends and lands on whole sectors, of 4 KiB at most.
    const SECTOR: usize = 4096;
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: as in `read_from`.
    let archive = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let file = archive.reopen(FILE_FLAG_NO_BUFFERING)?;
    let skip = (request.offset % SECTOR as u64) as usize;
    let span = (skip + size).next_multiple_of(SECTOR);
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(span + SECTOR).ok()?;
    bytes.resize(span + SECTOR, 0);
    let pad = bytes.as_ptr().align_offset(SECTOR);
    let read = file.seek_read(&mut bytes[pad..pad + span], request.offset - skip as u64);
    // The file may end inside the last sector, but not inside the source.
    if read.ok()? < skip + size {
        return None;
    }
    bytes.truncate(pad + skip + size);
    bytes.drain(..pad + skip);
    Some(bytes)
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let _zone = jaxe_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || inflate_into(source, out))
}

fn inflate_into(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables jaxe ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// A compressed request's source: borrowed from memory, or read from the
/// file.
fn read_source(request: &Request) -> Result<SourceBuf, HRESULT> {
    let _zone = jaxe_tracy::zone!("dstorage: read the source");
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(SourceBuf::Borrowed(bytes));
    }
    let mut bytes = ScratchBuf::take(&SCRATCH_A, size)?;
    read_into(request, &mut bytes)?;
    Ok(SourceBuf::Scratch(bytes))
}

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let _zone = jaxe_tracy::zone!("dstorage: read");
    stats::timed(Phase::Read, || read_from(request, out))
}

fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    #[cfg(feature = "bench")]
    let _producer = jaxe_gpu::producer_trace::time(jaxe_gpu::producer_trace::Kind::Read);
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe {
            std::slice::from_raw_parts(request.source.cast(), out.len())
        });
        return Ok(());
    }
    // SAFETY: a file object we created; `QueuedRequest` holds a reference on
    // it until the request finishes.
    let archive = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    if archive.radio_ui && crate::radio::logos::read(request.offset, out) {
        return Ok(());
    }
    let file = archive.reader(READER_SLOT.get());
    read_exact_with(
        out,
        request.offset,
        |buf, at| file.seek_read(buf, at),
        reclaim_scratch,
        std::thread::sleep,
    )
}

fn reclaim_scratch() {
    drop(SCRATCH_A.take());
    drop(SCRATCH_B.take());
    store::reclaim();
}

/// The waits before the later retries of a read Windows had no memory for,
/// in milliseconds: about 1.5 s for the whole request.
const RETRY_WAITS_MS: [u64; 8] = [2, 5, 10, 20, 50, 100, 300, 1000];

/// Out of memory, of a system pool, of working set quota or of commit: the
/// same read can succeed a moment later.
fn out_of_memory(error: &std::io::Error) -> bool {
    use windows_sys::Win32::Foundation::*;
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(
            ERROR_NOT_ENOUGH_MEMORY
                | ERROR_OUTOFMEMORY
                | ERROR_NO_SYSTEM_RESOURCES
                | ERROR_NONPAGED_SYSTEM_RESOURCES
                | ERROR_PAGED_SYSTEM_RESOURCES
                | ERROR_WORKING_SET_QUOTA
                | ERROR_COMMITMENT_LIMIT
        )
    )
}

// Recovery adapted from Elijah-J, skuza-oss/vodka #2619, and VGLALALA, #4657.
// At the Windows commit limit even a small read can fail. Retry only the
// unread suffix: at once after giving memory back, then after short waits.
fn read_exact_with(
    out: &mut [u8],
    offset: u64,
    mut read: impl FnMut(&mut [u8], u64) -> std::io::Result<usize>,
    reclaim: impl FnOnce(),
    mut wait: impl FnMut(Duration),
) -> Result<(), HRESULT> {
    let mut reclaim = Some(reclaim);
    let mut waits = RETRY_WAITS_MS.into_iter();
    let mut done = 0;
    while done < out.len() {
        let at = offset.checked_add(done as u64).ok_or(E_INVALIDARG)?;
        match read(&mut out[done..], at) {
            Ok(0) => return Err(END_OF_FILE),
            Ok(n) => done += n,
            Err(error) if out_of_memory(&error) => {
                if let Some(release) = reclaim.take() {
                    release();
                } else if let Some(ms) = waits.next() {
                    wait(Duration::from_millis(ms));
                } else {
                    return Err(from_win32(&error));
                }
            }
            Err(error) => return Err(from_win32(&error)),
        }
    }
    Ok(())
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`jaxe_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = jaxe_tracy::zone!("dstorage: into the destination");
    match into {
        Some(Destination::Title) => {}
        Some(Destination::Buffer(hold)) => {
            #[cfg(feature = "diagnostics")]
            let _timing = jaxe_gpu::mip_trace::span(
                jaxe_gpu::mip_trace::Kind::Storage,
                u64::from(request.destination_size),
            );
            // landed() credits the whole held range, even for short sources,
            // cache hits and decodes. Fresh allocations already have zero tails.
            let size = request.destination_size as usize;
            if len > size {
                return Err(E_INVALIDARG);
            }
            // SAFETY: enqueue registered this entire range and the hold keeps
            // it live. Concurrent requests own disjoint destinations.
            let out =
                unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), size) };
            let written = fill(&mut out[..len])?;
            if written > len {
                return Err(E_INVALIDARG);
            }
            if hold.reused() {
                out[written..].fill(0);
            }
            return Ok(());
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Destination::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    jaxe_gpu::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    jaxe_gpu::kernel_wrote(request.destination as usize, len);
    done.map(drop)
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
static QUEUE_VTABLE: Methods<12> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    #[test]
    fn only_slack_background_texture_work_can_be_deferred() {
        for class in 0..3 {
            assert_eq!(defer_decode(class, 16, 2, Duration::ZERO), class < 2);
            assert!(!defer_decode(class, 0, 2, Duration::ZERO));
            assert!(!defer_decode(class, 16, 32, Duration::ZERO));
            assert!(!defer_decode(class, 16, 2, Duration::from_millis(4)));
        }
    }

    #[test]
    fn only_eligible_readers_boost_for_backlog_or_age() {
        let priority =
            |class, backlog, ms| read_priority(-1, true, class, backlog, Duration::from_millis(ms));
        assert_eq!(priority(1, 7, 3), -1);
        assert_eq!(priority(1, 8, 0), 0);
        assert_eq!(priority(1, 1, 4), 0);
        assert_eq!(priority(1, 1, 29), 0);
        assert_eq!(priority(1, 1, 30), 1);
        assert_eq!(priority(2, 1, 10), 1);
        for fixed in -2..=2 {
            assert_eq!(
                read_priority(fixed, false, 2, 100, Duration::from_secs(1)),
                fixed
            );
        }
    }

    #[test]
    fn archive_readers_reuse_independent_handles_and_fall_back_to_original() {
        let archive = File {
            radio_ui: false,
            file: std::fs::File::open(std::env::current_exe().unwrap()).unwrap(),
            id: None,
            readers: OnceLock::from(vec![OnceLock::new(), OnceLock::from(None)].into_boxed_slice()),
        };
        let original = archive.reader(0).as_raw_handle();
        let other = archive.reader(1).as_raw_handle();
        assert_ne!(original, other);
        assert_eq!(archive.reader(1).as_raw_handle(), other);
        assert_eq!(archive.reader(2).as_raw_handle(), original);
        assert_eq!(archive.reader(3).as_raw_handle(), original);
        let mut signature = [0; 2];
        archive.reader(1).seek_read(&mut signature, 0).unwrap();
        assert_eq!(&signature, b"MZ");
    }

    #[test]
    fn resource_retry_resumes_at_first_unread_byte_and_is_bounded() {
        let mut offsets = Vec::new();
        let mut reclaimed = 0;
        let mut bytes = [0; 4];
        read_exact_with(
            &mut bytes,
            42,
            |buf, at| {
                offsets.push(at);
                match offsets.len() {
                    1 => {
                        buf[..2].copy_from_slice(b"ab");
                        Ok(2)
                    }
                    2 => Err(std::io::Error::from_raw_os_error(1450)),
                    _ => {
                        buf.copy_from_slice(b"cd");
                        Ok(2)
                    }
                }
            },
            || reclaimed += 1,
            |_| panic!("the first retry does not wait"),
        )
        .unwrap();
        assert_eq!(reclaimed, 1);
        assert_eq!(offsets, [42, 44, 44]);
        assert_eq!(&bytes, b"abcd");

        for (error, attempts) in [(1450, 10), (1455, 10), (8, 10), (5, 1)] {
            let mut calls = 0;
            let mut waited = Duration::ZERO;
            let mut reclaimed = 0;
            let result = read_exact_with(
                &mut bytes,
                0,
                |_, _| {
                    calls += 1;
                    Err(std::io::Error::from_raw_os_error(error))
                },
                || reclaimed += 1,
                |time| waited += time,
            );
            assert_eq!(
                result,
                Err(from_win32(&std::io::Error::from_raw_os_error(error)))
            );
            assert_eq!(calls, attempts);
            let retried = attempts > 1;
            assert_eq!(reclaimed, i32::from(retried));
            assert_eq!(waited.as_millis(), if retried { 1487 } else { 0 });
        }
        assert_eq!(
            read_exact_with(&mut bytes, 0, |_, _| Ok(0), || panic!(), |_| panic!()),
            Err(END_OF_FILE)
        );
    }

    #[test]
    fn a_reused_mip_zeros_short_storage_destinations_and_keeps_adjacent_parts() {
        use jaxe_gpu::mips;
        const SIZE: usize = 256 << 10;
        if std::env::var_os("JAXE_TEST_SHORT_MIP").is_none() {
            for (pool, demand) in [
                ("default", "default"),
                ("0", "0"),
                ("0", "1"),
                ("1", "0"),
                ("1", "1"),
                ("off", "off"),
            ] {
                let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
                cmd.args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env("JAXE_TEST_SHORT_MIP", "1");
                if pool == "default" {
                    cmd.env_remove("JAXE_MIP_READ_POOL")
                        .env_remove("JAXE_MIP_DEMAND_ZERO");
                } else {
                    cmd.env("JAXE_MIP_READ_POOL", pool)
                        .env("JAXE_MIP_DEMAND_ZERO", demand);
                }
                let child = cmd.output().unwrap();
                let output = String::from_utf8_lossy(&child.stdout);
                assert!(
                    child.status.success() && output.contains("1 passed"),
                    "pool={pool} demand={demand} {output} {}",
                    String::from_utf8_lossy(&child.stderr)
                );
            }
            return;
        }
        let open = |size| {
            let handle = mips::hand_out(&mips::Range {
                kind: mips::Kind::Whole,
                texinfo: 0,
                class: 0,
                desc: [0; 14],
                first: 0,
                size,
                cpu_read: true,
                shifted: false,
                content: None,
            });
            let at = mips::read_into(handle, 0, size).unwrap();
            mips::issued(handle);
            (handle, at)
        };
        let (old, ptr) = open(SIZE as u64);
        let previous = mips::destination(ptr as usize, SIZE);
        let delayed = mips::destination(ptr as usize, SIZE);
        // SAFETY: this test is the sole writer until landing the request.
        unsafe { ptr.write_bytes(0xa5, SIZE) };
        mips::landed(previous, true);
        mips::release(old);
        // Even after the map retires the read, an outstanding request can
        // keep its storage alive. A second allocation must be disjoint.
        let (other, second) = open(SIZE as u64);
        assert_ne!(ptr, second);
        let cancelled = mips::destination(second as usize, SIZE);
        std::thread::spawn(move || drop(delayed)).join().unwrap();
        let (handle, at) = open((SIZE - 16) as u64);
        mips::landed(cancelled, false);
        assert!(!mips::reads_pending(other));
        mips::release(other);
        let part = (SIZE - 16) / 2;
        let a = mips::destination(at as usize, part);
        let b = mips::destination(at as usize + part, part);
        let Destination::Buffer(hold) = &a else {
            panic!("missing transient buffer")
        };
        let pooled = !matches!(
            std::env::var("JAXE_MIP_READ_POOL").as_deref(),
            Ok("0" | "off")
        );
        assert_eq!(hold.reused(), pooled);
        if pooled {
            assert_eq!(at, ptr);
        }
        let src = [7u8; 17];
        let mut r = Request {
            options: MEMORY_SOURCE,
            destination: at.cast(),
            _page_offset: 0,
            destination_size: part as u32,
            source: src.as_ptr().cast(),
            offset: 0,
            source_size: src.len() as u32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        assert!(execute(&r, Some(&a)).is_ok());
        r.destination = at.wrapping_add(part).cast();
        // A stored or decoded result can also be shorter than its output slice.
        into_destination(&r, Some(&b), part, |out| {
            out[..3].fill(42);
            Ok(3)
        })
        .unwrap();
        // SAFETY: both synchronous writes ended, both holds are live.
        let bytes = unsafe { std::slice::from_raw_parts(at, 2 * part) };
        assert_eq!(&bytes[..17], &src);
        assert!(bytes[17..part].iter().all(|&b| b == 0));
        assert_eq!(&bytes[part..part + 3], &[42; 3]);
        assert!(bytes[part + 3..].iter().all(|&b| b == 0));
        mips::landed(b, true);
        assert!(mips::reads_pending(handle));
        mips::landed(a, true);
        assert!(!mips::reads_pending(handle));
        mips::release(handle);
    }

    /// One bit wrong in what a read brought, as from a damaged page of Windows' file cache: the
    /// request gets what the drive holds. The stream crosses a sector's end and ends the file.
    #[test]
    fn a_stream_damaged_on_its_way_in_is_read_from_the_drive_again() {
        const OFFSET: usize = 3 * 4096 - 7;
        let plain = b"hello world ".repeat(20);
        let mut room = [0; 300];
        let (good, _) = zlib_rs::compress_slice(&mut room, &plain, Default::default());
        let mut damaged = good.to_vec();
        damaged[9] ^= 0x10;
        let path = std::env::temp_dir().join(format!("jaxe-reread-{}", std::process::id()));
        // A request of `len` bytes whose read brought `damaged`, with `drive` in the file.
        let serve = |drive: &[u8], options, len: usize| {
            std::fs::write(&path, [&[0xEE; OFFSET], drive].concat()).unwrap();
            let file = Instance::create(
                Object::new("dstorage file", &FILE_VTABLE),
                File {
                    radio_ui: false,
                    file: std::fs::File::open(&path).unwrap(),
                    id: None,
                    readers: OnceLock::new(),
                },
            );
            let mut out = vec![0xAA; len];
            let r = Request {
                options,
                destination: out.as_mut_ptr().cast(),
                _page_offset: 0,
                destination_size: len as u32,
                source: file,
                offset: OFFSET as u64,
                source_size: damaged.len() as u32,
                intermediate_size: 0,
                tag: 0,
                name: std::ptr::null(),
            };
            let result = unpack(&r, 0, None, &damaged, &mut out);
            release::<File>(file.cast());
            result.map(|n| out[..n].to_vec())
        };
        assert_eq!(serve(good, ZLIB, plain.len()), Ok(plain.clone()));
        // Fails as before: the same damage in the file, a file that ends early, a result too
        // short to cover what the first try wrote, and a source in memory.
        assert_eq!(serve(&damaged, ZLIB, plain.len()), Err(INVALID_DATA));
        assert_eq!(serve(&good[1..], ZLIB, plain.len()), Err(INVALID_DATA));
        assert_eq!(serve(good, ZLIB, plain.len() + 1), Err(INVALID_DATA));
        assert_eq!(serve(good, ZLIB | MEMORY_SOURCE, plain.len()), Err(INVALID_DATA));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_failed_mip_fill_returns_the_error_and_retires_the_read() {
        use jaxe_gpu::mips;
        let handle = mips::hand_out(&mips::Range {
            kind: mips::Kind::Whole,
            texinfo: 0,
            class: 0,
            desc: [0; 14],
            first: 0,
            size: 32,
            cpu_read: true,
            shifted: false,
            content: None,
        });
        let at = mips::read_into(handle, 0, 32).unwrap();
        mips::issued(handle);
        let hold = mips::destination(at as usize, 32);
        let r = Request {
            options: MEMORY_SOURCE,
            destination: at.cast(),
            _page_offset: 0,
            destination_size: 32,
            source: std::ptr::null(),
            offset: 0,
            source_size: 0,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let result = into_destination(&r, Some(&hold), 32, |out| {
            out[..5].fill(42);
            Err(E_INVALIDARG)
        });
        assert_eq!(result, Err(E_INVALIDARG));
        assert_eq!(
            into_destination(&r, Some(&hold), 32, |_| Ok(33)),
            Err(E_INVALIDARG)
        );
        mips::landed(hold, result.is_ok());
        assert!(!mips::reads_pending(handle));
        assert!(matches!(
            mips::destination(at as usize, 32),
            Destination::Title
        ));
        mips::release(handle);
    }

    #[test]
    fn storage_worker_budget_reserves_small_cpu_capacity_and_honors_overrides() {
        for (threads, expected) in [
            (1, 1), (4, 2), (8, 2), (11, 2), (12, 3), (13, 3), (15, 3),
            (16, 4), (17, 16), (24, 16),
        ] {
            let baseline = dstorage_workers_for(Some(64), threads);
            assert_eq!(workers_from(None, threads, baseline), expected);
            assert_eq!(workers_from(Some("0"), threads, baseline), expected);
            assert_eq!(workers_from(Some("8"), threads, baseline), 8);
        }
        for ram in [None, Some(16), Some(24), Some(32), Some(64), Some(128)] {
            assert_eq!(dstorage_workers_for(ram, 12), 3);
            assert_eq!(dstorage_workers_for(ram, 16), 4);
        }
        assert_eq!(dstorage_workers_for(Some(16), 24), 4);
        assert_eq!(workers_from(Some("auto"), 16, 8), 4);
        assert_eq!(workers_from(Some(" 9 "), 16, 4), 9);
        assert_eq!(workers_from(Some("99"), 16, 4), 64);
        assert_eq!(workers_from(Some("auto"), 12, 8), 3);
        assert_eq!(workers_from(Some("auto"), 32, 16), 8);
    }

    #[test]
    fn first_poll_records_demand_once_and_a_reused_slot_rearms() {
        let e = StatusEntry::new();
        assert_eq!(e.poll(), S_OK);
        e.enqueue(2);
        e.mark_texture();
        assert_eq!(e.demand.load(Ordering::Acquire) & 7, 7);
        assert_eq!(e.demand.load(Ordering::Acquire) & 3, 3);
        assert_eq!(e.poll(), E_PENDING);
        assert_eq!(e.demand.load(Ordering::Acquire), 0);
        e.mark_texture();
        assert_eq!(e.demand.load(Ordering::Acquire), 0);
        assert_eq!(e.poll(), E_PENDING);
        e.result.store(S_OK, Ordering::Release);
        e.enqueue(0);
        assert_ne!(e.demand.load(Ordering::Acquire), 0);
        e.result.store(E_INVALIDARG, Ordering::Release);
        assert_eq!(e.poll(), E_INVALIDARG);
        assert_eq!(e.demand.load(Ordering::Acquire), 0);
    }

    fn test_scheduler() -> Lanes {
        Lanes {
            realtime_fifo: false,
            urgent_textures: false,
            urgent_passes: 0,
            poll_skips: 0,
            lanes: HashMap::new(),
            destinations: Default::default(),
            next_id: 0,
            next_seq: Default::default(),
            staged: 8,
            decoding: 0,
            decode_limit: usize::MAX,
            staging: 8,
            starved: false,
            skip_blocked: false,
            sleepers: 0,
            completion_waiters: 0,
            #[cfg(feature = "bench")]
            wake_counts: [0; 4],
            // The low priority lane has already consumed this round's credit.
            clock: [1_000, 0, 0],
            now: 0,
            lane_now: [0; 3],
        }
    }

    fn add_reads(lanes: &mut Lanes, id: u64, priority: i8, options: Vec<u64>) {
        let mut lane = Lane::new(priority, 8);
        for options in options {
            // This fixture only schedules reads, no file or destination is accessed.
            let r = Request {
                options: options | PAGE_DESTINATION,
                destination: std::ptr::null_mut(),
                _page_offset: 0,
                destination_size: 8,
                source: std::ptr::null(),
                offset: 0,
                source_size: 8,
                intermediate_size: 0,
                tag: 0,
                name: std::ptr::null(),
            };
            lane.unsubmitted
                .push(Command::Read(QueuedRequest::new(r), None));
        }
        lanes.lanes.insert(id, lane);
        lanes.submit(id);
    }

    #[test]
    fn realtime_starts_in_submission_order_despite_unequal_lane_credit() {
        let mut lanes = test_scheduler();
        lanes.realtime_fifo = true;
        add_reads(&mut lanes, 1, 2, vec![0, 0]);
        add_reads(&mut lanes, 2, 2, vec![0]);
        assert_eq!(lanes.start().unwrap().seq, 0);
        assert_eq!(lanes.start().unwrap().seq, 1);
    }

    #[test]
    fn realtime_preserves_high_priority_credit_and_staging_bypass() {
        let mut lanes = test_scheduler();
        lanes.realtime_fifo = true;
        add_reads(&mut lanes, 1, 2, vec![0, ZLIB]);
        add_reads(&mut lanes, 2, 2, vec![0]);
        add_reads(&mut lanes, 3, 1, vec![0]);
        assert_eq!(lanes.start().unwrap().lane, 1);
        // High priority can use its own credit even though the next realtime
        // request has to wait for staging space.
        assert_eq!(lanes.start().unwrap().lane, 3);
        assert!(lanes.start().is_none());
        lanes.skip_blocked = true;
        assert_eq!(lanes.start().unwrap().lane, 2);
        lanes.staged = 0;
        assert_eq!(lanes.start().unwrap().seq, 1);
    }

    #[test]
    fn byte_rotation_survives_opt_out_and_non_realtime_priorities() {
        for (priority, fifo) in [(2, false), (1, true), (0, true), (-1, true)] {
            let mut lanes = test_scheduler();
            lanes.realtime_fifo = fifo;
            add_reads(&mut lanes, 1, priority, vec![0, 0]);
            add_reads(&mut lanes, 2, priority, vec![0]);
            assert_eq!(lanes.start().unwrap().seq, 0);
            assert_eq!(lanes.start().unwrap().seq, 2);
        }
    }

    #[test]
    fn polled_realtime_status_can_pass_three_reads_then_fifo_resumes() {
        let mut lanes = test_scheduler();
        lanes.realtime_fifo = true;
        add_reads(&mut lanes, 1, 2, vec![0, 0]);
        add_reads(&mut lanes, 2, 2, vec![0; 4]);
        let array = Instance::create(
            Object::new("test status", &STATUS_VTABLE),
            StatusArray { entries: vec![StatusEntry::new()].into_boxed_slice() },
        ).cast();
        let status = Status { array, index: 0, submitted: Stamp::now() };
        status.entry().enqueue(2);
        lanes.lanes.get_mut(&2).unwrap().unsubmitted.push(Command::Status(status));
        lanes.submit(2);
        let first = lanes.start().unwrap();
        assert_eq!(first.seq, 0);
        // Keep the caller's reference through the final completion check.
        add_ref_instance(array);
        assert!(!is_complete(array, 0));
        for expected in [2, 3, 4, 1, 5] {
            let job = lanes.start().unwrap();
            assert_eq!(job.seq, expected);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(status_result(array, 0), S_OK);
        release(array);
        lanes.finish(&first, Ok(()));
        assert!(lanes.start().is_none());
    }

    #[test]
    fn polled_high_texture_heads_get_two_passes_without_starving_other_reads() {
        for (enabled, options, expected) in [
            (true, 2, [2, 2, 1, 2]),
            (false, 2, [1, 2, 2, 2]),
            (true, 0, [1, 2, 2, 2]),
        ] {
            let mut lanes = test_scheduler();
            lanes.urgent_textures = enabled;
            lanes.staged = 0;
            add_reads(&mut lanes, 1, 1, vec![0]);
            add_reads(&mut lanes, 2, 1, vec![options; 3]);
            let array = Instance::create(
                Object::new("test status", &STATUS_VTABLE),
                StatusArray { entries: vec![StatusEntry::new()].into_boxed_slice() },
            ).cast();
            let status = Status { array, index: 0, submitted: Stamp::now() };
            status.entry().enqueue(2);
            lanes.lanes.get_mut(&2).unwrap().unsubmitted.push(Command::Status(status));
            lanes.submit(2);
            add_ref_instance(array);
            assert!(!is_complete(array, 0));
            for id in expected {
                let job = lanes.start().unwrap();
                assert_eq!(job.lane, id);
                lanes.finish(&job, Ok(()));
            }
            assert_eq!(status_result(array, 0), S_OK);
            release(array);
        }
    }

    #[test]
    fn staging_bypass_keeps_lane_order_and_resumes_the_blocked_read() {
        let mut lanes = test_scheduler();
        for (id, priority, options) in [(1, 0, vec![ZLIB, 0]), (2, 0, vec![0]), (3, -1, vec![0])] {
            add_reads(&mut lanes, id, priority, options);
        }
        assert!(lanes.start().is_none());
        lanes.skip_blocked = true;
        let other = lanes.start().unwrap();
        assert_eq!((other.lane, other.seq, lanes.staged), (2, 2, 8));
        lanes.finish(&other, Ok(()));
        assert!(lanes.start().is_none());
        lanes.staged = 0;
        let first = lanes.start().unwrap();
        assert_eq!((first.lane, first.seq, lanes.staged), (1, 0, 8));
        lanes.finish(&first, Ok(()));
        assert_eq!(lanes.staged, 0);
        assert_eq!(lanes.start().unwrap().seq, 1);
        assert_eq!(lanes.start().unwrap().seq, 3);
    }

    // Both tests use the shared scheduler. Keep the manual start() in the
    // cancellation test from racing submissions in the live worker test.
    static QUEUE_TEST: Mutex<()> = Mutex::new(());

    fn queue_for_test() -> *mut Instance<Queue> {
        test_queue_with_priority(0)
    }

    fn test_queue_with_priority(priority: i8) -> *mut Instance<Queue> {
        let desc = QueueDesc {
            source_type: 0,
            capacity: 8,
            priority,
            name: std::ptr::null(),
            unknown: 1,
        };
        let mut raw = std::ptr::null_mut();
        assert_eq!(
            create_queue(std::ptr::null(), &desc, std::ptr::null(), &mut raw),
            S_OK
        );
        raw.cast()
    }

    #[test]
    #[ignore = "isolated scheduler with JAXE_STORAGE_LANES=1"]
    fn lane_enqueue_protects_the_destination_without_the_scheduler_lock() {
        let _guard = QUEUE_TEST.lock().unwrap();
        assert!(staging_enabled());
        let a = queue_for_test();
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE,
            destination: bytes.as_mut_ptr().cast(),
            _page_offset: 0,
            destination_size: 32,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: 32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let q = a as usize;
        let request = std::ptr::from_ref(&r) as usize;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let lock = scheduler().unwrap().lock();
            scope.spawn(move || {
                // Both the queue and request outlive this scope.
                enqueue_request(q as QueueRef, request as *const Request);
                tx.send(()).unwrap();
            });
            let done = rx.recv_timeout(std::time::Duration::from_secs(2));
            drop(lock);
            done.expect("enqueue depended on the scheduler");
        });
        assert!(destination_in_flight(at + 31, 1));
        assert!(!destination_in_flight(at + 32, 1));
        close(a);
        assert!(!destination_in_flight(at, 32));
        release(a);
    }

    #[test]
    fn cancelling_a_queue_leaves_an_overlapping_running_read_protected() {
        let _guard = QUEUE_TEST.lock().unwrap();
        let (a, b) = (queue_for_test(), queue_for_test());
        let mut bytes = [0u8; 96];
        let source = [1u8; 32];
        let at = bytes.as_ptr() as usize;
        let r = Request {
            options: MEMORY_SOURCE,
            destination: bytes.as_mut_ptr().cast(),
            _page_offset: 0,
            destination_size: 32,
            source: source.as_ptr().cast(),
            offset: 0,
            source_size: 32,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        enqueue_request(a, &r);
        enqueue_request(b, &r);
        enqueue_request(
            b,
            &Request {
                destination: bytes[64..].as_mut_ptr().cast(),
                ..r
            },
        );
        assert!(destination_in_flight(at + 64, 32));

        let scheduler = scheduler().unwrap();
        let job = {
            let mut lanes = scheduler.lock();
            // SAFETY: the test holds its newly created queue until `release`.
            let id = unsafe { (*a).state.id };
            lanes.submit(id);
            if let Some(stage) = &lanes.lanes[&id].stage {
                assert!(stage.lock().unwrap().destinations.meets(at, 32));
                assert!(!lanes.destinations.meets(at, 32));
            } else {
                assert!(lanes.destinations.meets(at, 32));
            }
            let job = lanes.start().expect("the submitted read");
            assert_eq!(job.lane, id);
            job
        };
        close(b);
        assert!(!destination_in_flight(at + 64, 32));
        assert!(destination_in_flight(at + 31, 1));
        scheduler.lock().finish(&job, Err(E_INVALIDARG));
        assert!(!destination_in_flight(at, 32));
        release(a);
        release(b);
    }

    #[test]
    #[ignore = "isolated 4C/8T process, manual 2 readers or Auto, optional support pack"]
    fn support_worker_policy_completes_real_batches() {
        let _guard = QUEUE_TEST.lock().unwrap();
        assert_eq!(jaxe_gpu::work::visible_processors(), Some(8));
        assert_eq!(crate::modules::placement::fast_core_count(), Some(4));
        let policy = scheduler().unwrap().streaming;
        assert_eq!(workers(), 2);
        let manual = std::env::var("JAXE_DSTORAGE_WORKERS").ok();
        let enabled = matches!(manual.as_deref(), None | Some("" | "auto"))
            || jaxe_core::support::requested("storage");
        let late = policy.read(0, 2, Duration::from_millis(8));
        eprintln!("workers=2 manual={manual:?} {policy:?}");
        assert_eq!((late.boost, late.cooperate), (enabled, enabled));
        let before = REALTIME_STARTS.load(Ordering::Relaxed);
        exercise_priority([6, 16].into_iter(), false, 2);
        assert!(REALTIME_STARTS.load(Ordering::Relaxed) >= before + 22);
    }

    #[test]
    #[ignore = "isolated automatic pool with six visible cores and six or twelve logical processors"]
    fn six_visible_cores_use_automatic_scheduling_and_complete_reads() {
        let _guard = QUEUE_TEST.lock().unwrap();
        let threads = jaxe_gpu::work::visible_processors().unwrap();
        let cores = crate::modules::placement::fast_core_count();
        let scheduler = scheduler().unwrap();
        let policy = scheduler.streaming;
        println!("threads={threads} fast_cores={cores:?} workers={} {policy:?}", workers());
        assert_eq!(cores, Some(6));
        assert!(matches!(threads, 6 | 12));
        assert_eq!(workers(), if threads == 6 { 2 } else { 3 });
        assert!(scheduler.lock().realtime_fifo);
        let late = policy.read(0, 2, Duration::from_millis(8));
        assert!(late.boost && late.cooperate);
        let before = REALTIME_STARTS.load(Ordering::Relaxed);
        exercise_priority([6, 16].into_iter(), false, 2);
        assert!(REALTIME_STARTS.load(Ordering::Relaxed) >= before + 22);
    }

    #[test]
    fn realtime_workers_publish_only_completed_batches() {
        let _guard = QUEUE_TEST.lock().unwrap();
        let before = REALTIME_STARTS.load(Ordering::Relaxed);
        exercise_priority([1, 0, 3, 6, 16].into_iter(), false, 2);
        let fifo = scheduler().unwrap().lock().realtime_fifo;
        if std::env::var_os("JAXE_STREAM_FIFO").is_none() {
            assert!(fifo);
        }
        if fifo {
            assert!(REALTIME_STARTS.load(Ordering::Relaxed) >= before + 26);
        }
    }

    #[test]
    fn storage_workers_publish_only_completed_batches() {
        let _guard = QUEUE_TEST.lock().unwrap();
        exercise([0, 1, 2, 6, 16, 1, 0].into_iter().cycle().take(224), false);
    }

    #[test]
    fn submitted_batches_keep_status_after_all_reads_and_allow_empty_batches() {
        let _guard = QUEUE_TEST.lock().unwrap();
        exercise([1, 0, 2, 1, 2, 0].into_iter().cycle().take(40), false);
    }

    #[test]
    #[ignore = "timing comparison on the host with JAXE_DSTORAGE_WORKERS=8"]
    fn compare_storage_wakes() {
        let _guard = QUEUE_TEST.lock().unwrap();
        exercise(std::iter::repeat_n(1, 256), false);
        for broadcast in [true, false, false, true] {
            let start = std::time::Instant::now();
            exercise([1, 0, 1, 2].into_iter().cycle().take(20_000), broadcast);
            println!("broadcast={broadcast}, elapsed={:?}", start.elapsed());
        }
    }

    fn exercise(counts: impl Iterator<Item = usize>, broadcast: bool) {
        exercise_priority(counts, broadcast, 0);
    }

    fn exercise_priority(counts: impl Iterator<Item = usize>, broadcast: bool, priority: i8) {
        let queue = test_queue_with_priority(priority);
        let mut raw = std::ptr::null_mut();
        assert_eq!(
            create_status_array(
                std::ptr::null(),
                1,
                std::ptr::null(),
                std::ptr::null(),
                &mut raw
            ),
            S_OK
        );
        let status: Array = raw.cast();
        let input = [0xabu8; 32];
        let mut output = [0u8; 32 * 16];
        for n in counts {
            output.fill(0);
            let dst = output.as_mut_ptr();
            for i in 0..n {
                let r = Request {
                    options: MEMORY_SOURCE,
                    destination: dst.wrapping_add(i * 32).cast(),
                    _page_offset: 0,
                    destination_size: 32,
                    source: input.as_ptr().cast(),
                    offset: 0,
                    source_size: 32,
                    intermediate_size: 0,
                    tag: 0,
                    name: std::ptr::null(),
                };
                enqueue_request(queue, &r);
            }
            enqueue_status(queue, status, 0);
            if broadcast {
                let scheduler = scheduler().unwrap();
                let mut lanes = scheduler.lock();
                // SAFETY: queue_for_test created this live queue.
                lanes.submit(unsafe { (*queue).state.id });
                scheduler.work.notify_all();
            } else {
                submit(queue);
            }
            let start = std::time::Instant::now();
            while !is_complete(status, 0) {
                if start.elapsed().as_secs() >= 3 {
                    close(queue);
                    panic!("storage worker stalled on {n} requests");
                }
                std::thread::yield_now();
            }
            assert_eq!(status_result(status, 0), S_OK);
            assert!(output[..n * 32].iter().all(|&b| b == 0xab));
            assert!(output[n * 32..].iter().all(|&b| b == 0));
        }
        close(queue);
        release(queue);
        release(status);
    }
}
