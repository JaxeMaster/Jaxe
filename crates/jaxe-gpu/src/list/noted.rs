//! List calls written down on the title's threads and run on threads of ours
//! (`JAXE_NOTED_LISTS=0` turns it off).
//!
//! The title's recording threads otherwise do the whole host side of each
//! draw inside its call, and where a frame has nine thousand draws the title
//! falls behind the card. With this on, a call appends its function and its
//! arguments to the list's own stream ([`note`]) and returns. Threads of ours
//! ([`worker`]) take the streams and make the same calls, in order, on the
//! same list, through the functions of `list.rs` unchanged. There is no
//! second list: whoever needs the host side of one first has its stream run
//! to the end ([`drain`]). A submission drains all it names ([`submitted`])
//! and runs the ones no thread has begun itself.
//!
//! What a call points at may be gone when it runs, so these are taken at the
//! call: arrays and structures, the render target and depth views in
//! descriptor slots, the note a table fill leaves for its thread
//! (`crate::tablefill`) and the size the engine set for a root view
//! (`crate::rootsize`). What D3D12 reads when the list runs (descriptor
//! tables, constants, upload memory) the title must leave alone until then,
//! which is later than any stream runs. The title's rewrites of its global
//! tables keep to that too: a block has one table for each half of the frame,
//! written at its first bind in a frame, before the draws that read it are
//! written down and after those of two frames ago were submitted (none met
//! another in 88 million binds of a lap).

use super::*;
use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::descriptor::RtvRecord;
use crate::mesh_emu::pairs;

mod mesh_pair;
mod profile;
pub(super) mod packet;
pub(super) use packet::record_bound;

/// Words after which a stream is handed to the threads while the title still
/// records (some sixty calls).
const CHUNK: usize = 512;

static ON: OnceLock<bool> = OnceLock::new();

/// Called before any title thread starts. Never change a live list's execution mode.
pub(super) fn select_immediate() -> bool {
    ON.set(false).is_ok()
}

/// Whether list calls are written down (unless `JAXE_NOTED_LISTS=0`; not with
/// fewer than eight processors, where the threads would take the title's).
pub(crate) fn on() -> bool {
    *ON.get_or_init(|| {
        let processors = crate::work::visible_processors().unwrap_or(8);
        let on = std::env::var("JAXE_NOTED_LISTS")
            .map_or(processors >= 8, |v| matches!(v.trim(), "1" | "on" | "true" | "yes"))
            && crate::host::host().is_some();
        if on {
            let asked = std::env::var("JAXE_NOTED_THREADS").ok()
                .and_then(|v| v.trim().parse().ok()).or_else(jaxe_core::config::translation_choice);
            let n = threads(asked, processors);
            for i in 0..n {
                let can_yield = i + 1 == n && n > 1 && asked.is_none();
                if let Err(e) = std::thread::Builder::new()
                    .name(format!("jaxe-noted-{i}"))
                    .spawn(move || worker(can_yield))
                {
                    tracing::warn!(error = %e, "noted lists: a thread did not start");
                }
            }
            tracing::info!(threads = n, "noted lists: the title's list calls run on threads of ours (JAXE_NOTED_LISTS)");
        }
        on
    })
}

/// Half the processors, two to eight, unless asked.
fn threads(asked: Option<usize>, processors: usize) -> usize {
    asked.map_or((processors / 2).clamp(2, 8), |n| n.clamp(1, 32))
}

/// A list's calls not yet made.
#[derive(Default)]
pub(super) struct Stream {
    /// The words of the calls since the last hand-over. Only the thread that
    /// records the list (or submits it, once closed) touches them.
    open: UnsafeCell<Vec<u64>>,
    // Recording thread only, just like open. Zero after a chunk boundary.
    candidate_end: std::cell::Cell<usize>,
    candidate_edits: std::cell::Cell<usize>,
    // Recording thread only. Keep the 512-word handoff at the original call,
    // even when indexed calls occupy fewer words in the physical stream.
    saved_words: std::cell::Cell<usize>,
    // First word of an extendible native record. Recording thread only.
    packet: std::cell::Cell<Option<usize>>,
    // Physical end and sync mask of the most recent eligible UAV ordering.
    // Any other recorded command changes the end, even if it is a packet.
    last_uav: std::cell::Cell<Option<(usize, u32)>>,
    demand: std::sync::atomic::AtomicUsize,
    line: Mutex<Line>,
    ended: Condvar,
}
// SAFETY: only the recording thread touches the open words, the mesh
// candidate and the saved word count. Workers use the locked line.
unsafe impl Send for Stream {}
// SAFETY: as above.
unsafe impl Sync for Stream {}

#[derive(Default)]
struct Line {
    chunks: VecDeque<Vec<u64>>,
    /// A thread is at the list; no other may be.
    running: bool,
}

/// A list with calls to make.
struct Job(usize, Arc<Stream>, #[cfg(feature = "bench")] Option<std::time::Instant>);

impl Job {
    fn new(this: usize, stream: Arc<Stream>) -> Self {
        Self(
            this,
            stream,
            #[cfg(feature = "bench")]
            crate::producer_trace::work_start(),
        )
    }
}

static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
static GIVEN: Condvar = Condvar::new();

mod admission;
mod demand;
pub(crate) use demand::stall_scope;
/// Streams' memory, to be used again.
static SPARE: Mutex<Vec<Vec<u64>>> = Mutex::new(Vec::new());

// The spare pool owns no pending calls. Continuing a multi-chunk
// stream while the pool is busy must not park a worker that owns a
// list the submitting thread is draining.
fn spare_buffers() -> Option<std::sync::MutexGuard<'static, Vec<Vec<u64>>>> {
    use std::sync::TryLockError;
    match SPARE.try_lock() {
        Ok(spare) => Some(spare),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

fn recording_buffer() -> Vec<u64> {
    let available = spare_buffers().and_then(|mut spare| spare.pop());
    available.unwrap_or_else(|| Vec::with_capacity(CHUNK + 256))
}

fn recycle_words(mut words: Vec<u64>) {
    words.clear();
    if let Some(mut spare) = spare_buffers()
        && spare.len() < 1024
    {
        spare.push(words);
    }
}

/// Calls made, streams a submission ran itself, and submissions' waits in
/// microseconds, since the last report.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn stream<'a>(this: This) -> &'a Arc<Stream> {
    // SAFETY: the title passes one of our lists; only this field is named, so
    // a thread making the list's calls keeps the rest to itself.
    unsafe { &*std::ptr::addr_of!((*this.cast::<List>()).noted) }
}

/// Makes one call from its argument words.
type Run = unsafe fn(This, *mut u64);

/// Appends a call: `fill` pushes its argument words.
fn note(this: This, run: Run, fill: impl FnOnce(&mut Vec<u64>)) {
    if this.is_null() {
        return;
    }
    let s = stream(this);
    // SAFETY: the recording thread's own ([`Stream::open`]).
    let open = unsafe { &mut *s.open.get() };
    if open.capacity() == 0 {
        *open = recording_buffer();
    }
    append(open, run, fill);
    if full(s, open.len()) {
        hand_over(this, s);
    }
}

fn append(open: &mut Vec<u64>, run: Run, fill: impl FnOnce(&mut Vec<u64>)) {
    let at = open.len();
    open.push(run as usize as u64);
    open.push(0);
    fill(open);
    open[at + 1] = open.len() as u64;
}

fn full(s: &Stream, words: usize) -> bool {
    words + s.saved_words.get() >= CHUNK
}

fn take_open(s: &Stream) -> Vec<u64> {
    s.candidate_end.set(0);
    s.candidate_edits.set(0);
    s.saved_words.set(0);
    s.packet.set(None);
    s.last_uav.set(None);
    // SAFETY: the recording thread's own.
    std::mem::take(unsafe { &mut *s.open.get() })
}

/// Gives the open words to the threads.
fn hand_over(this: This, s: &Arc<Stream>) {
    let words = take_open(s);
    if words.is_empty() {
        return;
    }
    let mut line = lock(&s.line);
    line.chunks.push_back(words);
    // (One at the list sees the chunk before it leaves.)
    let give = !line.running && line.chunks.len() == 1;
    drop(line);
    if give {
        lock(&JOBS).push_back(Job::new(this as usize, s.clone()));
        GIVEN.notify_one();
    }
}

/// Makes the list's calls handed over, unless a thread is at it.
fn run_line(this: This, s: &Arc<Stream>) -> bool {
    translate(
        this,
        s,
        false,
        #[cfg(feature = "bench")]
        None,
    )
}

fn translate(
    this: This,
    s: &Arc<Stream>,
    background: bool,
    #[cfg(feature = "bench")] queue: Option<crate::producer_trace::QueueTime>,
) -> bool {
    // Drop the scope after the stream mutex, including on early release.
    #[cfg(feature = "bench")]
    let _activity;
    let mut line = lock(&s.line);
    if line.running || line.chunks.is_empty() {
        return false;
    }
    line.running = true;
    #[cfg(feature = "bench")]
    {
        let site = if background { "list_worker" } else { "list_local" };
        _activity = crate::producer_trace::activity(site, Some(this as usize)).map(|mut activity| {
            activity.queue = queue;
            activity
        });
    }
    // Check for completion before recycling the last buffer. For a
    // continuing stream, return the previous buffer outside the line lock.
    let mut previous = None;
    while !line.chunks.is_empty() {
        if background && demand::paused(s) {
            // Release ownership before requeueing. A racing drain may
            // finish the list first, just as with an initial handoff.
            line.running = false;
            s.ended.notify_all();
            drop(line);
            #[cfg(feature = "bench")]
            if let Some(mut activity) = _activity {
                activity.paused();
            }
            lock(&JOBS).push_back(Job::new(this as usize, s.clone()));
            GIVEN.notify_one();
            if let Some(words) = previous {
                recycle_words(words);
            }
            return false;
        }
        let mut words = line.chunks.pop_front().unwrap();
        drop(line);
        if let Some(finished) = previous {
            recycle_words(finished);
        }
        make(this, &mut words);
        previous = Some(words);
        line = lock(&s.line);
    }
    line.running = false;
    // (Told under the lock: a drained list may be freed right after.)
    s.ended.notify_all();
    drop(line);
    #[cfg(feature = "bench")]
    drop(_activity);
    // The submitter may already have freed the list. Only touch the
    // detached words from here on.
    if let Some(words) = previous {
        recycle_words(words);
    }
    true
}

#[test]
fn completed_list_wakes_the_submitter_even_when_the_spare_pool_is_busy() {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    unsafe fn signal(this: This, _: *mut u64) {
        // SAFETY: the worker owns this sender through the entire replay.
        let tx = unsafe { &*this.cast::<std::sync::mpsc::Sender<()>>() };
        tx.send(()).unwrap();
    }
    let stream = Arc::new(Stream::default());
    let (tx, rx) = channel::<()>();
    let mut words = Vec::new();
    append(&mut words, signal, |_| {});
    lock(&stream.line).chunks.push_back(words);
    let pool = lock(&SPARE);
    let work = stream.clone();
    let worker = std::thread::spawn(move || run_line(std::ptr::from_ref(&tx).cast(), &work));
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let (line, _) = stream.ended
        .wait_timeout_while(lock(&stream.line), Duration::from_secs(3), |line| line.running)
        .unwrap();
    let completed = !line.running && line.chunks.is_empty();
    drop(line);
    drop(pool);
    assert!(worker.join().unwrap());
    assert!(completed);
}

#[test]
fn busy_spare_pool_does_not_block_the_second_recorded_chunk() {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    unsafe fn record(this: This, _: *mut u64) {
        // SAFETY: the sender belongs to the replay thread.
        let tx = unsafe { &*this.cast::<std::sync::mpsc::Sender<()>>() };
        tx.send(()).unwrap();
    }
    let stream = Arc::new(Stream::default());
    for _ in 0..2 {
        let mut words = Vec::new();
        append(&mut words, record, |_| {});
        lock(&stream.line).chunks.push_back(words);
    }
    let (tx, rx) = channel::<()>();
    let pool = lock(&SPARE);
    let worker = std::thread::spawn(move || {
        let fresh = recording_buffer();
        assert!(fresh.is_empty());
        run_line(std::ptr::from_ref(&tx).cast(), &stream)
    });
    let completed = (0..2).all(|_| rx.recv_timeout(Duration::from_secs(3)).is_ok());
    drop(pool);
    assert!(worker.join().unwrap());
    assert!(completed);
}

/// Makes the calls in `words`, in order.
fn make(this: This, words: &mut [u64]) {
    #[cfg(feature = "bench")]
    let work = crate::producer_trace::work();
    let (end, base) = (words.len(), words.as_mut_ptr());
    let (mut at, mut calls) = (0, 0);
    let mut totals = packet::Totals::default();
    while at < end {
        // Zero cannot be a Run pointer. Native blocks have the same end
        // offset as ordinary records and never span a worker handoff.
        #[cfg(feature = "bench")]
        let start = crate::producer_trace::work_start();
        if words[at] == 0 {
            let next = words[at + 1] as usize;
            let count = packet::execute(this, &words[at + 2..next], &mut totals);
            #[cfg(feature = "bench")]
            crate::producer_trace::operation(start, "list_packet", count);
            calls += count;
            at = next;
            continue;
        }
        // SAFETY: [`note`] wrote a function, where the call ends, then the
        // arguments that function takes.
        unsafe {
            let run: Run = std::mem::transmute::<usize, Run>(*base.add(at) as usize);
            run(this, base.add(at + 2));
            at = *base.add(at + 1) as usize;
        }
        #[cfg(feature = "bench")]
        crate::producer_trace::operation(start, "list_callback", 1);
        calls += 1;
    }
    #[cfg(feature = "bench")]
    if let Some(work) = work {
        work.finish("list_chunk", calls);
    }
    totals.publish();
    if crate::native_trials::options().roots {
        crate::draw::native_roots::publish();
    }
    COUNTS[0].fetch_add(calls, Relaxed);
    profile::chunk(end);
}

/// Waits until every call of the list written down so far is made, making
/// them here if no thread has begun. Called on the thread that records it.
pub(crate) fn drain(this: This) {
    if this.is_null() || !on() {
        return;
    }
    drain_list(this, &mut profile::Submission::default());
}

fn drain_list(this: This, sample: &mut profile::Submission) {
    let s = stream(this);
    let words = take_open(s);
    if !words.is_empty() {
        lock(&s.line).chunks.push_back(words);
    }
    loop {
        if sample.run(|| run_line(this, s)) {
            continue;
        }
        let line = lock(&s.line);
        if line.running {
            #[cfg(feature = "bench")]
            let _waiting = crate::producer_trace::activity("list_wait", Some(this as usize));
            sample.wait(|| drop(s.ended.wait(line).unwrap_or_else(|e| e.into_inner())));
        } else if line.chunks.is_empty() {
            return;
        }
    }
}

/// The title submits `lists`: their calls are made when this returns. The
/// threads take streams from the front, so this one begins at the back.
pub(crate) fn submitted(lists: &[This]) {
    if !on() {
        return;
    }
    let began = std::time::Instant::now();
    // Demand already excludes unrelated jobs across the whole queue.
    // Keep the older bounded promotion available when demand is disabled.
    let demand = demand::enter(lists);
    if demand.is_none() {
        admission::prefer(lists);
    }
    let mut sample = profile::Submission::begin();
    for &this in lists.iter().rev().filter(|l| !l.is_null()) {
        COUNTS[1].fetch_add(u64::from(sample.run(|| run_line(this, stream(this)))), Relaxed);
    }
    for &this in lists.iter().filter(|l| !l.is_null()) {
        drain_list(this, &mut sample);
    }
    let elapsed = began.elapsed();
    #[cfg(feature = "bench")]
    crate::producer_trace::since("list_submit", began, lists.len() as u64);
    sample.finish(elapsed);
    COUNTS[2].fetch_add(elapsed.as_micros() as u64, Relaxed);
}

/// The report line, over `frames` frames.
pub(crate) fn line(frames: f64) {
    if on() && frames > 0.0 {
        if pairs::mode() != pairs::Mode::Off {
            pairs::report();
        }
        let [calls, own, us] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames);
        profile::report(frames);
        tracing::info!(
            "noted lists (JAXE_NOTED_LISTS), a frame: {calls:.0} calls written down and made, {own:.1} streams made by the submitting thread, {:.2} ms in submissions until all were made",
            us / 1000.0
        );
    }
}

fn worker(can_yield: bool) {
    crate::host::frame_thread();
    loop {
        #[cfg(feature = "bench")]
        let mut parking = crate::producer_trace::Parking::default();
        let job = {
            let mut jobs = lock(&JOBS);
            loop {
                match demand::next(&mut jobs) {
                    Some(job) => break job,
                    None => {
                        #[cfg(feature = "bench")]
                        let sleep = crate::producer_trace::work_start().map(|at| (at, !jobs.is_empty()));
                        jobs = GIVEN.wait(jobs).unwrap_or_else(|e| e.into_inner());
                        #[cfg(feature = "bench")]
                        if let Some((at, pending)) = sleep {
                            parking.slept(at, pending);
                        }
                    }
                }
            }
        };
        #[cfg(feature = "bench")]
        let queue = crate::producer_trace::dequeued(job.2);
        #[cfg(feature = "bench")]
        parking.finish();
        let Job(this, s, ..) = job;
        // Yield at most once per job on one automatic worker. Neither
        // the submitter nor a worker holding a list lock ever waits here.
        if can_yield && crate::work::serving_late_read() && crate::frame_lab::policy("worker", true) {
            crate::frame_lab::activated("worker");
            crate::work::LIST_YIELDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::yield_now();
        }
        // (A list drained and freed since has no chunk left: its address is
        // then never followed.)
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            translate(
                this as This,
                &s,
                true,
                #[cfg(feature = "bench")]
                queue,
            )
        }));
        if made.is_err() {
            tracing::error!("noted lists: a list call panicked on a thread of ours; aborting");
            std::process::abort();
        }
    }
}

// ---------------------------------------------------------------------------
// The calls.

/// An argument as a word of a stream.
trait Word: Copy {
    fn word(self) -> u64;
    fn unword(w: u64) -> Self;
}
macro_rules! word {
    ($($t:ty: |$v:ident| $to:expr, |$w:ident| $from:expr;)*) => { $(impl Word for $t {
        #[inline(always)]
        fn word(self) -> u64 { let $v = self; $to }
        #[inline(always)]
        fn unword($w: u64) -> Self { $from }
    })* };
}
word! {
    u8: |v| u64::from(v), |w| w as u8;
    u32: |v| u64::from(v), |w| w as u32;
    i32: |v| u64::from(v as u32), |w| w as u32 as i32;
    u64: |v| v, |w| w;
    f32: |v| u64::from(v.to_bits()), |w| f32::from_bits(w as u32);
    This: |v| v as usize as u64, |w| w as usize as This;
}

/// Copies `count` items behind the words pushed so far, for a function that
/// finds them there. A null or empty array leaves nothing.
fn push_items<T: Copy>(w: &mut Vec<u64>, items: *const T, count: usize) {
    if items.is_null() || count == 0 {
        return;
    }
    const { assert!(align_of::<T>() <= 8) };
    let (at, bytes) = (w.len(), size_of::<T>() * count);
    w.resize(at + bytes.div_ceil(8), 0);
    // SAFETY: the title passes `count` items; the words hold them.
    unsafe { std::ptr::copy_nonoverlapping(items.cast::<u8>(), w[at..].as_mut_ptr().cast::<u8>(), bytes) };
}

/// Recorded lists pack five 32-bit arguments into three words by default.
/// The two header words and the replay order stay the same. Set
/// JAXE_COMPACT_INDEXED=0 or off and restart to use seven-word records.
fn compact_indexed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "JAXE_COMPACT_INDEXED", "compact indexed draws")
}

fn pack_indexed(indices: u32, instances: u32, first: u32, base: i32, instance: u32) -> [u64; 3] {
    [
        u64::from(indices) | (u64::from(instances) << 32),
        u64::from(first) | (u64::from(base as u32) << 32),
        u64::from(instance),
    ]
}

fn unpack_indexed([counts, offsets, instance]: [u64; 3]) -> (u32, u32, u32, i32, u32) {
    (
        counts as u32,
        (counts >> 32) as u32,
        offsets as u32,
        (offsets >> 32) as i32,
        instance as u32,
    )
}

extern "system" fn packed_draw(
    this: This, indices: u32, instances: u32, first: u32, base: i32, instance: u32,
) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the recorder below always appends three complete words.
        let (n, count, first, base, instance) = unpack_indexed(unsafe { w.cast::<[u64; 3]>().read() });
        profile::indexed(40);
        state::draw_indexed(this, n, count, first, base, instance);
    }
    if !this.is_null() {
        let s = stream(this);
        s.saved_words.set(s.saved_words.get() + 2);
        note(this, run, |w| w.extend(pack_indexed(indices, instances, first, base, instance)));
    }
}

/// A call with plain arguments, made later as it came.
macro_rules! plain {
    ($($name:ident = $real:path, ($($a:ident: $t:ty),*) $(=> $counter:ident($bytes:literal))?;)*) => { $(
        extern "system" fn $name(this: This, $($a: $t),*) {
            unsafe fn run(this: This, w: *mut u64) {
                let mut i = 0..;
                // SAFETY: the words pushed below, in the same order.
                $(let $a = unsafe { <$t as Word>::unword(*w.add(i.next().unwrap_or(0))) };)*
                $(profile::$counter($bytes);)?
                $real(this, $($a),*);
            }
            note(this, run, |w| w.extend([$($a.word()),*]));
        }
    )* };
}
plain! {
    draw = state::draw, (vertices: u32, instances: u32, first: u32, base: u32);
    draw_indexed = state::draw_indexed, (indices: u32, instances: u32, first: u32, base: i32, instance: u32) => indexed(56);
    dispatch = state::dispatch, (x: u32, y: u32, z: u32) => dispatch(40);
    dispatch_flags = dispatch_x, (x: u32, y: u32, z: u32, flags: u32) => dispatch(48);
    dispatch_mesh = state::dispatch_mesh, (x: u32, y: u32, z: u32);
    dispatch_mesh_x = state::dispatch_mesh_x, (x: u32, flags: u64, indirect: u64, payload: u64);
    indirect = execute_indirect, (signature: This, max: u32, arguments: This, at: u64, count: This, count_at: u64);
    copy_buffer = copy_buffer_region, (dst: This, dst_at: u64, src: This, src_at: u64, len: u64);
    copy_whole = copy_resource, (dst: This, src: This);
    copy_whole_x = copy_resource_x, (dst: This, src: This, flags: u32);
    copy_bytes = copy_memory, (dst: u64, src: u64, len: u64, flags: u32);
    resolved = resolve, (dst: This, dst_sub: u32, src: This, src_sub: u32, format: u32);
    topology = state::topology, (kind: u32);
    stencil_ref = state::stencil_ref, (reference: u32);
    depth_bounds = state::depth_bounds, (min: f32, max: f32);
    quad_mask = state::quad_mask, (mask: u64);
    pipeline = set_pipeline, (bound: This);
    compute_constant = state::compute_constant, (slot: u32, value: u32, at: u32);
    plain_graphics_constant = state::graphics_constant, (slot: u32, value: u32, at: u32);
    compute_view = state::compute_view, (slot: u32, address: u64);
    plain_graphics_view = state::graphics_view, (slot: u32, address: u64);
    value32 = write32, (address: u64, value: u32, flush: u32, flags: u32);
    value64 = write64, (address: u64, value: u64, flush: u32, flags: u32);
    wait32 = wait_value, (address: u64, comparison: u32, reference: u64);
    wait64 = wait_value64, (address: u64, comparison: u32, reference: u64);
    query_begin = begin_query, (heap: This, kind: u32, index: u32);
    query_end = end_query, (heap: This, kind: u32, index: u32);
    query_resolve = resolve_queries, (heap: This, kind: u32, first: u32, count: u32, to: This, at: u64);
    cache_action = sync_cache, (flags: u32, control: u32, address: u64, size: u64);
    earlier_work = sync_wait, (flags: u32, control: u32, address: u64, size: u64);
}

extern "system" fn graphics_constant(this: This, slot: u32, value: u32, at: u32) {
    if !mesh_pair::edit(this, pairs::Edit::Constant(slot, value, at), 5) {
        plain_graphics_constant(this, slot, value, at);
    }
}

extern "system" fn graphics_view(this: This, slot: u32, address: u64) {
    if !mesh_pair::edit(this, pairs::Edit::View(slot, address, 0), 4) {
        plain_graphics_view(this, slot, address);
    }
}

// Native indirect calls have exactly one uncounted record. Replay still
// resolves the original objects, validates the layout, and accounts for
// queries at the normal point. Preserve the logical eight-word cut.
fn compact_indirect(this: This, signature: This, arguments: This, at: u64) {
    let s = stream(this);
    s.saved_words.set(s.saved_words.get() + 3);
    note(this, mesh_pair::single, |w| w.extend([signature.word(), arguments.word(), at]));
}

fn native_indirect(mode: pairs::Mode, mesh: bool) -> fn(This, This, This, u64) {
    if mesh && mode != pairs::Mode::Off {
        mesh_pair::record
    } else {
        compact_indirect
    }
}

/// Engine entry points in workers mode share the ordinary stream with their
/// bindings, queries and fallbacks. Match the method selected by functions().
/// Enhanced-barrier devices can also select the mesh pairing recorder.
pub(super) fn record_native(this: This, work: native::Work, single_mesh: bool) {
    use native::Work;
    match work {
        Work::Vertices(n, count, first) => draw(this, n, count, first, 0),
        Work::Indices(n, count, first, base) if compact_indexed() => {
            packed_draw(this, n, count, first, base, 0)
        }
        Work::Indices(n, count, first, base) => draw_indexed(this, n, count, first, base, 0),
        Work::Groups(x, y, z) => dispatch(this, x, y, z),
        Work::Mesh(n) => dispatch_mesh(this, n, 1, 1),
        Work::Indirect { signature, buffer, offset } => {
            let record = native_indirect(pairs::mode(), single_mesh);
            record(this, signature as This, buffer as This, offset)
        }
    }
}

/// `items`, or null if the call passed none.
///
/// # Safety
/// `w` holds whether there are items, then the items.
unsafe fn items_at<T>(w: *mut u64) -> *const T {
    // SAFETY: the caller's.
    if unsafe { *w } != 0 { unsafe { w.add(1) }.cast_const().cast() } else { std::ptr::null() }
}
/// What [`items_at`] reads.
fn push_maybe<T: Copy>(w: &mut Vec<u64>, items: *const T, count: usize) {
    w.push(u64::from(!items.is_null()));
    push_items(w, items, count);
}

/// A call with one array of `count` items.
macro_rules! array {
    ($($name:ident = $real:path, $t:ty;)*) => { $(
        extern "system" fn $name(this: This, count: u32, items: *const $t) {
            unsafe fn run(this: This, w: *mut u64) {
                // SAFETY: the count, then the items.
                let (count, items) = unsafe { (*w as u32, items_at(w.add(1))) };
                $real(this, count, items);
            }
            note(this, run, |w| {
                w.push(count.word());
                push_maybe(w, items, count as usize);
            });
        }
    )* };
}
array! {
    viewports = state::viewports, windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;
    scissors = state::scissors, windows::Win32::Foundation::RECT;
    heaps = state::heaps, This;
}

extern "system" fn barriers(this: This, count: u32, items: *const Barrier) -> u32 {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the count, then the barriers.
        let (count, items) = unsafe { (*w as u32, items_at(w.add(1))) };
        barrier(this, count, items);
    }
    if !items.is_null() && count > 0 {
        note(this, run, |w| {
            w.push(count.word());
            push_maybe(w, items, count as usize);
        });
    }
    0
}

/// The count, the groups, then each group's records. A group's pointer holds
/// the place of its records in the words until the call is made.
extern "system" fn groups(this: This, count: u32, groups: *const u8) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: as written below.
        let (count, groups) = unsafe {
            for g in 0..*w as usize {
                let records = w.add(2 + 2 * g);
                if *records != 0 {
                    *records = w.add(*records as usize) as u64;
                }
            }
            (*w as u32, w.add(1).cast_const().cast())
        };
        barrier_groups(this, count, groups);
    }
    if groups.is_null() || count == 0 || count > crate::barriers::MOST_GROUPS {
        // Refused by the reader, which records a full barrier for them.
        drain(this);
        barrier_groups(this, count, groups);
        return;
    }
    let trial = crate::native_trials::options();
    if count == 1 && !this.is_null() && trial.sync
        // SAFETY: exactly one live group for the duration of this call.
        && let Some(sync) = unsafe { crate::barriers::single_uav(groups) }
    {
        let s = stream(this);
        // SAFETY: only the recording thread owns the open stream.
        let len = unsafe { (*s.open.get()).len() };
        if crate::native_trials::profile() {
            crate::native_trials::UAV_ELIGIBLE.add(1);
            if s.last_uav.get().is_some_and(|(end, _)| end == len) {
                crate::native_trials::UAV_ADJACENT.add(1);
            }
        }
        if s.last_uav.get() == Some((len, sync)) {
            // The original global orders the same accesses, with no command
            // in between. Preserve the ten-word logical handoff point.
            s.saved_words.set(s.saved_words.get() + 10);
            crate::native_trials::SYNC_SAVED.add(1);
            if full(s, len) { hand_over(this, s); }
            return;
        }
        let words = if trial.barriers { 5 } else { 10 };
        s.last_uav.set(Some((len + words, sync)));
    }
    if count == 1 && !this.is_null() && trial.barriers
        // SAFETY: one live group. The iterator is consumed before returning.
        && let Some(scopes) = unsafe { crate::barriers::buffer_scopes(groups) }
    {
        unsafe fn buffers(this: This, w: *mut u64) {
            if let Some(list) = host_list(this) {
                // SAFETY: count followed by two fully initialized words per
                // Global, repr(C), alignment 4. The stream lives for this call.
                let scopes = unsafe {
                    std::slice::from_raw_parts(w.add(1).cast::<crate::barriers::Global>(), *w as usize)
                };
                crate::barriers::title_buffers(list, scopes);
                crate::native_trials::BUFFERS.add(scopes.len() as u64);
            }
        }
        let s = stream(this);
        let count = scopes.len();
        // Omit the group header and three resource words per buffer.
        s.saved_words.set(s.saved_words.get() + 2 + 3 * count);
        note(this, buffers, |w| {
            w.push(count as u64);
            for g in scopes {
                w.extend([g.sync, g.access].map(|[a, b]| u64::from(a) | (u64::from(b) << 32)));
            }
        });
        return;
    }
    note(this, run, |w| {
        let from = w.len();
        w.push(count.word());
        push_items(w, groups.cast::<[u64; 2]>(), count as usize);
        for g in 0..count as usize {
            let at = from + 1 + 2 * g;
            let (kind, n) = (w[at] as u32, (w[at] >> 32) as u32);
            let records = w[at + 1] as *const u64;
            w[at + 1] = u64::from(!records.is_null());
            // (Records of an unknown kind or number are never read.)
            if let Some(words) = crate::barriers::record_words(kind)
                && !records.is_null()
                && (1..=crate::barriers::MOST_RECORDS).contains(&n)
            {
                w[at + 1] = (w.len() - from) as u64;
                push_items(w, records, words * n as usize);
            }
        }
    });
}

extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the factor or none.
        state::blend_factor(this, unsafe { items_at(w) });
    }
    note(this, run, |w| push_maybe(w, factor, 1));
}

macro_rules! constants {
    ($($name:ident = $real:path;)*) => { $(
        extern "system" fn $name(this: This, slot: u32, count: u32, values: *const u32, at: u32) {
            unsafe fn run(this: This, w: *mut u64) {
                // SAFETY: three words, then the values.
                let ([slot, count, at], values) = unsafe { (*w.cast::<[u64; 3]>(), items_at(w.add(3))) };
                $real(this, slot as u32, count as u32, values, at as u32);
            }
            note(this, run, |w| {
                w.extend([slot.word(), count.word(), at.word()]);
                push_maybe(w, values, count as usize);
            });
        }
    )* };
}
constants! {
    compute_constants = state::compute_constants;
    graphics_constants = state::graphics_constants;
}

/// With the note the fill of that table left for this thread.
fn table_bound<const BATCH: bool>(this: This, compute: bool, slot: u32, handle: u64) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the five words pushed below.
        let [compute, slot, handle, filled, layout] = unsafe { *w.cast::<[u64; 5]>() };
        let filled = (filled != 0).then_some(layout);
        with_state(this, |_, s| s.set_table_as(compute != 0, slot as u32, handle, filled));
    }
    let filled = crate::tablefill::noted(handle);
    if BATCH && mesh_pair::edit(this, pairs::Edit::Table(slot, handle, filled), 7) {
        return;
    }
    note(this, run, |w| {
        w.extend([
            u64::from(compute),
            slot.word(),
            handle,
            u64::from(filled.is_some()),
            filled.unwrap_or(0),
        ]);
    });
}
extern "system" fn compute_table(this: This, slot: u32, handle: u64) {
    table_bound::<false>(this, true, slot, handle);
}
extern "system" fn graphics_table<const BATCH: bool>(this: This, slot: u32, handle: u64) {
    table_bound::<BATCH>(this, false, slot, handle);
}

/// With the size the engine's setter stored on this thread.
fn view_bound<const BATCH: bool>(this: This, compute: bool, uav: bool, slot: u32, address: u64) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the four words pushed below.
        let [compute, slot, address, size] = unsafe { *w.cast::<[u64; 4]>() };
        with_state(this, |_, s| s.set_view(compute != 0, slot as u32, address, size));
    }
    let size = state::root_size(compute, uav, slot, address);
    if BATCH && mesh_pair::edit(this, pairs::Edit::View(slot, address, size), 6) {
        return;
    }
    note(this, run, |w| w.extend([u64::from(compute), slot.word(), address, size]));
}
extern "system" fn compute_srv(this: This, slot: u32, address: u64) {
    view_bound::<false>(this, true, false, slot, address);
}
extern "system" fn graphics_srv<const BATCH: bool>(this: This, slot: u32, address: u64) {
    view_bound::<BATCH>(this, false, false, slot, address);
}
extern "system" fn compute_uav(this: This, slot: u32, address: u64) {
    view_bound::<false>(this, true, true, slot, address);
}
extern "system" fn graphics_uav(this: This, slot: u32, address: u64) {
    view_bound::<false>(this, false, true, slot, address);
}

extern "system" fn index_buffer(this: This, view: *const crate::draw::IndexView) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the view or none.
        state::index_buffer(this, unsafe { items_at(w) });
    }
    note(this, run, |w| push_maybe(w, view, 1));
}
extern "system" fn vertex_buffers(
    this: This,
    start: u32,
    count: u32,
    views: *const crate::draw::VertexView,
) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: start, count, then the views.
        let ([start, count], views) = unsafe { (*w.cast::<[u64; 2]>(), items_at(w.add(2))) };
        state::vertex_buffers(this, start as u32, count as u32, views);
    }
    note(this, run, |w| {
        w.extend([start.word(), count.word()]);
        push_maybe(w, views, count as usize);
    });
}

/// A recorded view, or zeros.
type View = [u64; 5];

extern "system" fn targets(
    this: This,
    count: u32,
    handles: *const u64,
    one_range: i32,
    depth: *const u64,
) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the count, the depth handle and its view, the handles,
        // then their views.
        let (depth, depth_view, handles, views) = unsafe {
            let n = *w as usize;
            (
                *w.add(1),
                RtvRecord::from_words(*w.add(2).cast::<View>()),
                std::slice::from_raw_parts(w.add(7).cast_const(), n),
                std::slice::from_raw_parts(w.add(7 + n).cast_const().cast::<View>(), n),
            )
        };
        let view = |i: usize| RtvRecord::from_words(views[i]);
        with_state(this, |list, s| s.set_targets_as(list, handles, view, depth, depth_view));
    }
    let count = if handles.is_null() { 0 } else { count as usize };
    // SAFETY: the title passes a handle or null.
    let depth = unsafe { depth.as_ref() }.copied().unwrap_or(0);
    note(this, run, |w| {
        w.extend([count as u64, depth]);
        w.extend(RtvRecord::words(crate::descriptor::dsv_record(depth)));
        let from = w.len();
        for i in 0..count {
            // SAFETY: the title passes `count` handles, or the first of a
            // range of views of 128 bytes.
            w.push(unsafe { if one_range != 0 { *handles + 128 * i as u64 } else { *handles.add(i) } });
        }
        for i in from..from + count {
            let view = crate::descriptor::rtv_record(w[i]);
            w.extend(RtvRecord::words(view));
        }
    });
}

extern "system" fn clear_colour(
    this: This,
    handle: u64,
    color: *const [f32; 4],
    count: u32,
    rects: *const Rect,
) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the view, the colour, the count, then the rectangles.
        let (view, color, count, rects) = unsafe {
            (*w.cast::<View>(), *w.add(5).cast::<[f32; 4]>(), *w.add(7) as u32, items_at(w.add(8)))
        };
        if let Some(view) = RtvRecord::from_words(view) {
            clear_rtv_as(this, view, &color, count, rects);
        }
    }
    let Some(view) = crate::descriptor::rtv_record(handle).filter(|_| !color.is_null()) else {
        return;
    };
    if count == 0 && crate::native_trials::options().transfer {
        // SAFETY: non-null four-component colour supplied by this call.
        return packet::color(this, view, unsafe { color.read_unaligned() });
    }
    note(this, run, |w| {
        w.extend(RtvRecord::words(Some(view)));
        push_items(w, color, 1);
        w.push(count.word());
        push_maybe(w, rects, count as usize);
    });
}
extern "system" fn clear_depth(
    this: This,
    handle: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rects: *const Rect,
) {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the view, four words, then the rectangles.
        let (view, [flags, depth, stencil, count], rects) =
            unsafe { (*w.cast::<View>(), *w.add(5).cast::<[u64; 4]>(), items_at(w.add(9))) };
        if let Some(view) = RtvRecord::from_words(view) {
            let (depth, stencil) = (f32::unword(depth), stencil as u8);
            clear_dsv_as(this, view, flags as u32, depth, stencil, count as u32, rects);
        }
    }
    let Some(view) = crate::descriptor::dsv_record(handle) else {
        return;
    };
    if count == 0 && crate::native_trials::options().transfer {
        return packet::depth(this, view, flags, depth, stencil);
    }
    note(this, run, |w| {
        w.extend(RtvRecord::words(Some(view)));
        w.extend([flags.word(), depth.word(), stencil.word(), count.word()]);
        push_maybe(w, rects, count as usize);
    });
}

extern "system" fn copy_texture(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
) {
    const PLACE: usize = size_of::<CopyLocation>().div_ceil(8);
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: x, y, z, both places, then the box or none.
        let ([x, y, z], dst, src, source_box) = unsafe {
            (
                *w.cast::<[u64; 3]>(),
                w.add(3).cast_const().cast(),
                w.add(3 + PLACE).cast_const().cast(),
                items_at(w.add(3 + 2 * PLACE)),
            )
        };
        copy_texture_region(this, dst, x as u32, y as u32, z as u32, src, source_box);
    }
    if dst.is_null() || src.is_null() {
        return;
    }
    note(this, run, |w| {
        w.extend([x.word(), y.word(), z.word()]);
        push_items(w, dst, 1);
        push_items(w, src, 1);
        push_maybe(w, source_box, 1);
    });
}
#[allow(clippy::too_many_arguments)] // the method's own arguments
extern "system" fn copy_texture_x(
    this: This,
    dst: *const CopyLocation,
    x: u32,
    y: u32,
    z: u32,
    src: *const CopyLocation,
    source_box: *const [u32; 6],
    _flags: u32,
) {
    copy_texture(this, dst, x, y, z, src, source_box);
}

/// The memory is the title's at once; the draw state is told of it in turn.
extern "system" fn upload(this: This, size: u32, alignment: u32) -> *mut u8 {
    unsafe fn run(this: This, w: *mut u64) {
        // SAFETY: the address and the size.
        let [at, size] = unsafe { *w.cast::<[u64; 2]>() };
        with_state(this, |_, s| s.upload_block(at, size));
    }
    let at = upload_memory(this, size, alignment);
    if !at.is_null() {
        note(this, run, |w| w.extend([at as u64, size.word()]));
    }
    at
}

extern "system" fn closed(this: This) -> HRESULT {
    unsafe fn run(this: This, _: *mut u64) {
        close(this);
    }
    if !this.is_null() {
        note(this, run, |_| ());
        hand_over(this, stream(this));
    }
    S_OK
}
extern "system" fn begun(this: This, allocator: This, pipeline: This) -> HRESULT {
    drain(this);
    reset(this, allocator, pipeline)
}
extern "system" fn begun_x(this: This, allocator: This, pipeline: This, flags: u32) -> HRESULT {
    drain(this);
    reset_x(this, allocator, pipeline, flags)
}
extern "system" fn released(this: This) -> u32 {
    drain(this);
    list_release(this)
}

/// The methods written down, by their slot in older titles' lists as in
/// [`METHODS`]; every other slot is the table's own.
const NOTED: &[(usize, *const ())] = &[
    (2, released as *const ()),
    (9, closed as *const ()),
    (10, begun as *const ()),
    (12, draw as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer as *const ()),
    (16, copy_texture as *const ()),
    (17, copy_whole as *const ()),
    (19, resolved as *const ()),
    (20, topology as *const ()),
    (21, viewports as *const ()),
    (22, scissors as *const ()),
    (23, blend_factor as *const ()),
    (24, stencil_ref as *const ()),
    (25, pipeline as *const ()),
    (26, barriers as *const ()),
    (28, query_begin as *const ()),
    (29, query_end as *const ()),
    (30, query_resolve as *const ()),
    (32, heaps as *const ()),
    (35, compute_table as *const ()),
    (36, graphics_table::<false> as *const ()),
    (37, compute_constant as *const ()),
    (38, plain_graphics_constant as *const ()),
    (39, compute_constants as *const ()),
    (40, graphics_constants as *const ()),
    (41, compute_view as *const ()),
    (42, plain_graphics_view as *const ()),
    (43, compute_srv as *const ()),
    (44, graphics_srv::<false> as *const ()),
    (45, compute_uav as *const ()),
    (46, graphics_uav as *const ()),
    (47, index_buffer as *const ()),
    (48, vertex_buffers as *const ()),
    (50, targets as *const ()),
    (51, clear_depth as *const ()),
    (52, clear_colour as *const ()),
    (59, indirect as *const ()),
    (60, copy_bytes as *const ()),
    (68, depth_bounds as *const ()),
    (69, value32 as *const ()),
    (70, value64 as *const ()),
    (71, wait32 as *const ()),
    (72, wait64 as *const ()),
    (78, dispatch_flags as *const ()),
    (83, copy_texture_x as *const ()),
    (84, copy_whole_x as *const ()),
    (98, dispatch_mesh_x as *const ()),
    (127, dispatch_mesh as *const ()),
    (129, cache_action as *const ()),
    (130, earlier_work as *const ()),
    (137, begun_x as *const ()),
];
/// Those of [`NEWER_METHODS`], by their slot there.
const NEWER_NOTED: &[(usize, *const ())] = &[
    (142, quad_mask as *const ()),
    (146, groups as *const ()),
    (148, upload as *const ()),
];

const fn table(newer: bool) -> [*const (); 160] {
    let mut f = list_table(newer);
    let mut i = 0;
    while i < NOTED.len() {
        let (slot, method) = NOTED[i];
        f[if newer { newer_slot(slot) } else { slot }] = method;
        i += 1;
    }
    let mut i = 0;
    while newer && i < NEWER_NOTED.len() {
        f[NEWER_NOTED[i].0] = NEWER_NOTED[i].1;
        i += 1;
    }
    f
}
pub(super) static FUNCTIONS: Table<160> = Table(table(false));
pub(super) static NEWER_FUNCTIONS: Table<160> = Table(table(true));

const fn pair_table(newer: bool) -> Table<160> {
    let mut f = table(newer);
    f[if newer { newer_slot(59) } else { 59 }] = mesh_pair::indirect as *const ();
    Table(f)
}

pub(super) static PAIR_FUNCTIONS: Table<160> = pair_table(false);
pub(super) static NEWER_PAIR_FUNCTIONS: Table<160> = pair_table(true);

const fn compact_table(newer: bool, paired: bool) -> Table<160> {
    let mut f = if paired { pair_table(newer) } else { Table(table(newer)) };
    f.0[if newer { newer_slot(13) } else { 13 }] = packed_draw as *const ();
    f
}

pub(super) static COMPACT: [[Table<160>; 2]; 2] = [
    [compact_table(false, false), compact_table(false, true)],
    [compact_table(true, false), compact_table(true, true)],
];

// Select the four batch-aware setters only on eligible lists. Ordinary
// lists keep their original methods and do no candidate checks per bind.
const fn batch_table(newer: bool, compact: bool) -> Table<160> {
    let mut f = if compact { compact_table(newer, true) } else { pair_table(newer) };
    f.0[if newer { newer_slot(36) } else { 36 }] = graphics_table::<true> as *const ();
    f.0[if newer { newer_slot(38) } else { 38 }] = graphics_constant as *const ();
    f.0[if newer { newer_slot(42) } else { 42 }] = graphics_view as *const ();
    f.0[if newer { newer_slot(44) } else { 44 }] = graphics_srv::<true> as *const ();
    f
}

pub(super) static BATCHED: [[Table<160>; 2]; 2] = [
    [batch_table(false, false), batch_table(false, true)],
    [batch_table(true, false), batch_table(true, true)],
];

pub(super) fn functions(newer: bool) -> &'static Table<160> {
    if newer && let Some(table) = packet::methods() {
        return table;
    }
    if mesh_pair::batching() {
        return &BATCHED[newer as usize][compact_indexed() as usize];
    }
    if compact_indexed() {
        return &COMPACT[newer as usize][(pairs::mode() != pairs::Mode::Off) as usize];
    }
    match (newer, pairs::mode()) {
        (false, pairs::Mode::Off) => &FUNCTIONS,
        (true, pairs::Mode::Off) => &NEWER_FUNCTIONS,
        (false, _) => &PAIR_FUNCTIONS,
        (true, _) => &NEWER_PAIR_FUNCTIONS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_indirect_matches_the_ordinary_and_pairing_list_slots() {
        let slot = newer_slot(59);
        for (mode, table) in [
            (pairs::Mode::Off, &NEWER_FUNCTIONS),
            (pairs::Mode::Observe, &NEWER_PAIR_FUNCTIONS),
            (pairs::Mode::Execute, &NEWER_PAIR_FUNCTIONS),
        ] {
            let paired = table.0[slot] == mesh_pair::indirect as *const ();
            assert_eq!(native_indirect(mode, true) as *const () == mesh_pair::record as *const (), paired);
            assert_eq!(native_indirect(mode, false) as *const (), compact_indirect as *const ());
        }
    }

    /// Every method the layer runs is written down, but the ones that only
    /// answer or do nothing.
    #[test]
    fn every_recording_method_is_written_down() {
        let plain = [0, 7, 8, 33, 34, 73, 99, 124];
        for newer in [false, true] {
            let noted = table(newer);
            for (slot, method) in METHODS.iter().chain(&MORE_METHODS) {
                let at = if newer { newer_slot(*slot) } else { *slot };
                assert_eq!(noted[at] == *method, plain.contains(slot), "slot {slot}");
            }
        }
        for (slot, method) in NEWER_METHODS {
            assert_ne!(table(true)[slot], method, "slot {slot}");
        }
    }

    #[test]
    #[ignore = "isolated D3D12 host with JAXE_NOTED_LISTS=1"]
    fn indexed_method_reaches_recording_hook_and_drains_real_list() {
        use std::ptr::null;
        assert!(on());
        let mut allocator = null();
        let mut list = null();
        assert_eq!(create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
        assert_eq!(create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list), S_OK);
        type Draw = extern "system" fn(This, u32, u32, u32, i32, u32);
        let slot = if crate::device::newer() { newer_slot(13) } else { 13 };
        // SAFETY: indexed draw slot of our live list, with its ABI.
        let draw = unsafe { std::mem::transmute::<*const (), Draw>(*(*list).table().add(slot)) };
        draw(list, 0, 1, 0, -7, 0);
        let s = stream(list);
        let scope = demand::enter(&[list]);
        let active = jaxe_core::config::frame_feature("JAXE_TRANSLATE_DEMAND")
            || std::env::var("JAXE_TRANSLATE_DEMAND").is_ok_and(|v| v.trim().eq_ignore_ascii_case("auto"));
        assert_eq!(scope.is_some(), active);
        assert!(!demand::paused(s));
        assert_eq!(demand::paused(&Stream::default()), active);
        drop(scope);
        assert!(!demand::paused(&Stream::default()));
        // SAFETY: this test is the sole recording thread.
        let len = || unsafe { (*s.open.get()).len() };
        let disabled = std::env::var("JAXE_COMPACT_INDEXED")
            .is_ok_and(|v| v.trim() == "0" || v.trim().eq_ignore_ascii_case("off"));
        assert_eq!(len(), if disabled { 7 } else { 5 });
        assert_eq!(with_recording(list, |_, _| true), Some(true));
        assert_eq!(len(), 0);
        draw(list, 0, 1, 0, -8, 0);
        submitted(&[list]);
        assert_eq!(len(), 0);
        let profiling = std::env::var("JAXE_NOTED_PROFILE").is_ok_and(|v| v.trim() == "1");
        let bytes = if disabled { 112 } else { 80 };
        let expected = if profiling { [2, bytes, 0, 0, 2, bytes] } else { [0; 6] };
        assert_eq!(profile::traffic(), expected);
        profile::report(1.0);
        assert_eq!(profile::traffic(), [0; 6]);
        assert_eq!(released(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }

    #[test]
    #[ignore = "isolated D3D12 host with JAXE_NOTED_LISTS=1"]
    fn native_workers_record_after_bindings_and_drain_on_submission() {
        check_native_stream(native::Mode::Workers);
    }

    #[test]
    #[ignore = "isolated D3D12 host with JAXE_NOTED_LISTS=1"]
    fn native_callback_workers_preserve_binding_order_and_drain_on_submission() {
        check_native_stream(native::Mode::WorkerCallbacks);
    }

    fn check_native_stream(mode: native::Mode) {
        use std::ptr::null;
        let mut device = null();
        let iid = guid(
            0x5405c344,
            0xd457,
            0x444e,
            [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
        );
        assert_eq!(crate::device::create(null(), &crate::device::CHECKED_VERSION, &iid, &mut device), S_OK);
        crate::require_gameplay_device().unwrap();
        assert!(native::select(mode));
        assert!(on());
        assert!(!native::select(native::Mode::Direct));
        let mut allocator = null();
        let mut list = null();
        assert_eq!(create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
        assert_eq!(create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list), S_OK);
        let s = stream(list);
        // SAFETY: live resources and sole recording thread. The chunk is below CHUNK.
        unsafe {
            assert!(native::target(allocator as usize).is_none());
            topology(list, 4);
            let target = native::target(list as usize).unwrap();
            assert_eq!(target.handles_callbacks(), mode == native::Mode::WorkerCallbacks);
            target.emit(native::Work::Indices(0, 1, 0, -7));
            let words = &*s.open.get();
            assert_eq!(words[2], 4);
            assert_eq!(words[1], 3);
            assert_eq!(words.len(), if compact_indexed() { 8 } else { 10 });
            let base = if !compact_indexed() {
                words[8] as i32
            } else if crate::native_trials::options().bind {
                assert_eq!(words[3], 0);
                words[7] as i32
            } else {
                (words[6] >> 32) as i32
            };
            assert_eq!(base, -7);
            submitted(&[list]);
            assert!((*s.open.get()).is_empty());
        }
        assert_eq!(released(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }

    #[test]
    #[ignore = "isolated device with recorded lists"]
    fn native_uncounted_indirect_uses_five_words_and_preserves_cut() {
        use std::ptr::null;
        assert!(on());
        let mut allocator = null();
        let mut list = null();
        assert_eq!(create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
        assert_eq!(create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list), S_OK);
        // Test the recording boundary with a null signature so that ordinary
        // validation at replay returns before touching any argument resource.
        let s = stream(list);
        record_native(list, native::Work::Indirect { signature: 0, buffer: 0, offset: u64::MAX }, false);
        // SAFETY: sole recorder and well below a chunk boundary.
        let words = unsafe { &*s.open.get() };
        assert_eq!(words.len(), 5);
        assert_eq!(&words[2..], &[0, 0, u64::MAX]);
        assert!(!full(s, CHUNK - 4));
        assert!(full(s, CHUNK - 3));
        submitted(&[list]);
        assert_eq!(s.saved_words.get(), 0);
        assert_eq!(released(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }

    #[test]
    fn batching_only_changes_four_graphics_bindings_in_both_list_layouts() {
        for newer in [false, true] {
            let slots = [36, 38, 42, 44].map(|i| if newer { newer_slot(i) } else { i });
            for compact in [false, true] {
                let plain = if compact { compact_table(newer, true) } else { pair_table(newer) };
                let batch = batch_table(newer, compact);
                for i in 0..160 {
                    assert_eq!(batch.0[i] != plain.0[i], slots.contains(&i), "slot {i}");
                }
            }
        }
    }

    #[test]
    fn compact_indexed_preserves_signed_offsets_and_neighbor_methods() {
        for newer in [false, true] {
            for paired in [false, true] {
                let compact = compact_table(newer, paired);
                let plain = if paired { pair_table(newer) } else { Table(table(newer)) };
                let index = if newer { newer_slot(13) } else { 13 };
                for i in 0..160 {
                    if i == index {
                        assert_eq!(compact.0[i], packed_draw as *const ());
                    } else {
                        assert_eq!(compact.0[i], plain.0[i]);
                    }
                }
            }
        }
        for base in [i32::MIN, -9, 0, i32::MAX] {
            let args = pack_indexed(u32::MAX, 23, 0x80000007, base, u32::MAX);
            assert_eq!(unpack_indexed(args), (u32::MAX, 23, 0x80000007, base, u32::MAX));
        }
    }

    #[test]
    fn mixed_stream_replays_in_order_and_keeps_original_chunk_boundary() {
        unsafe fn read(this: This, w: *mut u64) {
            // SAFETY: this test supplies a private vector and a packed draw.
            unsafe {
                let out = &mut *this.cast_mut().cast::<Vec<i32>>();
                out.push(unpack_indexed(w.cast::<[u64; 3]>().read()).3);
            }
        }
        unsafe fn marker(this: This, _: *mut u64) {
            // SAFETY: as for read.
            unsafe { (*this.cast_mut().cast::<Vec<i32>>()).push(0) };
        }
        let s = Stream::default();
        let mut w = Vec::new();
        append(&mut w, read, |v| v.extend(pack_indexed(1, 2, 3, -7, 4)));
        assert_eq!(w.len() * 8, 40);
        append(&mut w, marker, |_| ());
        append(&mut w, read, |v| v.extend(pack_indexed(5, 6, 7, 9, 8)));
        s.saved_words.set(4);
        assert!(!full(&s, CHUNK - 5));
        assert!(full(&s, CHUNK - 4));
        let mut out: Vec<i32> = Vec::new();
        make(std::ptr::from_mut(&mut out).cast(), &mut w);
        assert_eq!(out, [-7, 0, 9]);
        s.candidate_end.set(9);
        drop(take_open(&s));
        assert_eq!(s.candidate_end.get(), 0);
        assert!(!full(&s, CHUNK - 1));
    }

    #[test]
    fn threads_follow_the_processor_unless_asked() {
        assert_eq!(threads(None, 16), 8);
        assert_eq!(threads(None, 32), 8);
        assert_eq!(threads(None, 2), 2);
        assert_eq!(threads(Some(3), 16), 3);
    }

    #[test]
    fn arguments_come_back_as_they_went() {
        assert_eq!(f32::unword((-0.5f32).word()), -0.5);
        assert_eq!(i32::unword((-7i32).word()), -7);
        let mut w = Vec::new();
        push_maybe(&mut w, [1u32, 2, 3].as_ptr(), 3);
        assert_eq!(w, [1, 1 | 2 << 32, 3]);
        // SAFETY: what was just written.
        assert_eq!(unsafe { *items_at::<[u32; 3]>(w.as_mut_ptr()) }, [1, 2, 3]);
        let mut none = Vec::new();
        push_maybe(&mut none, std::ptr::null::<u32>(), 9);
        assert_eq!(none, [0]);
    }
}

#[cfg(all(test, feature = "bench"))]
pub(crate) fn replay_trace_fixture(queued_at: Option<std::time::Instant>) {
    unsafe fn slow(_: This, _: *mut u64) {
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let stream = Arc::new(Stream::default());
    let mut words = Vec::new();
    append(&mut words, slow, |_| {});
    lock(&stream.line).chunks.push_back(words);
    // The test callback ignores the list pointer.
    let replay = || translate(std::ptr::null(), &stream, true, crate::producer_trace::dequeued(queued_at));
    assert!(replay());
    assert!(!replay());
}

#[cfg(test)]
mod recording_checks {
    use super::*;
    #[test]
    #[ignore = "isolated D3D12 worker, enable JAXE_NOTED_LISTS"]
    fn native_dynamic_state_reaches_the_list_and_preserves_cut_accounting() {
        use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;
        use windows::Win32::Foundation::RECT;
        use std::ptr::null;
        let mut device = null();
        let iid = guid(0x5405c344, 0xd457, 0x444e, [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39]);
        assert_eq!(crate::device::create(null(), &crate::device::CHECKED_VERSION, &iid, &mut device), S_OK);
        crate::require_gameplay_device().unwrap();
        assert!(native::select(native::Mode::WorkerCallbacks));
        let (mut allocator, mut list) = (null(), null());
        assert_eq!(create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
        assert_eq!(create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list), S_OK);
        let s = stream(list);
        let enabled = std::env::var("JAXE_NATIVE_STATE").as_deref() == Ok("1");
        // SAFETY: the live list uses the newer vtable. Arrays remain valid through each call.
        unsafe {
            let f = &*list.cast::<*const *const ()>();
            let ia: extern "system" fn(This, u32) = std::mem::transmute(*f.add(newer_slot(20)));
            let vp: extern "system" fn(This, u32, *const D3D12_VIEWPORT) =
                std::mem::transmute(*f.add(newer_slot(21)));
            let sc: extern "system" fn(This, u32, *const RECT) = std::mem::transmute(*f.add(newer_slot(22)));
            let blend: extern "system" fn(This, *const [f32; 4]) = std::mem::transmute(*f.add(newer_slot(23)));
            let stencil: extern "system" fn(This, u32) = std::mem::transmute(*f.add(newer_slot(24)));
            let mut viewport = D3D12_VIEWPORT { Width: 320., Height: 200., MaxDepth: 1., ..Default::default() };
            let rect = RECT { left: -1, top: 3, right: 301, bottom: 198 };
            ia(list, 4);
            vp(list, 1, &viewport);
            sc(list, 1, &rect);
            blend(list, &[0.25, 0.5, 0.75, 1.0]);
            stencil(list, 7);
            viewport.Width = 1.;
            assert_eq!((*s.open.get()).len() + s.saved_words.get(), 24);
            assert_eq!((*s.open.get()).len(), if enabled { 14 } else { 24 });
            assert_eq!(super::super::with_recording(list, |_, s| s.native_state_probe()),
                       Some((4, 320., -1, Some(0.75), Some(7))));
            assert_eq!(s.saved_words.get(), 0);
            vp(list, 2, [viewport; 2].as_ptr());
            blend(list, null());
            stencil(list, 11);
            assert_eq!(super::super::with_recording(list, |_, s| s.native_state_probe()),
                       Some((4, 1., -1, None, Some(11))));
        }
        assert_eq!(crate::native_trials::DIRECT_STATE.get(), if enabled { 6 } else { 0 });
        assert_eq!(released(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }

    #[test]
    #[ignore = "isolated D3D12 device, recorded lists with native bindings"]
    fn native_list_combines_bindings_and_drains_across_a_boundary() {
        use std::ptr::null;
        let mut device = null();
        let iid = guid(0x5405c344, 0xd457, 0x444e, [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39]);
        assert_eq!(crate::device::create(null(), &crate::device::CHECKED_VERSION, &iid, &mut device), S_OK);
        crate::require_gameplay_device().unwrap();
        assert!(native::select(native::Mode::WorkerCallbacks));
        let (mut allocator, mut list) = (null(), null());
        assert_eq!(create_allocator(null(), 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
        assert_eq!(create_list(null(), 0, 0, allocator, null(), &LIST_IIDS[0], &mut list), S_OK);
        let s = stream(list);
        // SAFETY: the live list uses the newer method layout. No other thread
        // records to its open chunk, even when a completed chunk is handed off.
        unsafe {
            let f = &*list.cast::<*const *const ()>();
            let constant: extern "system" fn(This, u32, u32, u32) =
                std::mem::transmute(*f.add(newer_slot(38)));
            constant(list, 0, 5, 0);
            constant(list, 0, 7, 1);
            let target = native::target(list as usize).unwrap();
            target.emit(native::Work::Groups(0, 1, 1));
            let words = &*s.open.get();
            assert_eq!(words.len(), 8, "uncombined stream has {} words", words.len());
            assert_eq!(s.saved_words.get(), 7);
            let gfx: extern "system" fn(This, u32, u64) =
                std::mem::transmute(*f.add(newer_slot(42)));
            let compute: extern "system" fn(This, u32, u64) =
                std::mem::transmute(*f.add(newer_slot(41)));
            gfx(list, 1, 256);
            compute(list, 1, 512);
            gfx(list, 1, 256);
            constant(list, 1, 1, 0);
            gfx(list, 1, 256);
            gfx(list, 1, 768);
            assert_eq!(super::super::with_recording(list, |_, state| {
                (state.same_root_view(false, 1, 768, 0), state.same_root_view(true, 1, 512, 0))
            }), Some((true, true)));
            assert_eq!(crate::native_trials::HITS.get(), 1);
            assert_eq!(crate::native_trials::DESCRIPTORS.get(), 5);
            // Ordinary methods separate blocks without requiring a handoff.
            let blocks = crate::native_trials::BLOCKS.get();
            let commands = crate::native_trials::COMMANDS.get();
            for i in 0..12 {
                gfx(list, 1, 768);
                constant(list, 0, i, 0);
                topology(list, 4);
            }
            drain(list);
            assert_eq!(crate::native_trials::BLOCKS.get() - blocks, 12);
            assert_eq!(crate::native_trials::COMMANDS.get() - commands, 24);
            assert_eq!(crate::native_trials::HITS.get(), 13);
            assert_eq!(crate::native_trials::DESCRIPTORS.get(), 17);
            if crate::native_trials::options().sync {
                let barrier: extern "system" fn(This, u32, *const u8) =
                    std::mem::transmute(*f.add(146));
                let emit = |mask: u32| {
                    let record = [(mask as u64) * 0x100000001, 0x1000000010, 0, 0, u64::MAX];
                    let header = [0x100000002u64, record.as_ptr() as u64];
                    barrier(list, 1, header.as_ptr().cast());
                };
                emit(0x80);
                emit(0x80);
                assert_eq!((*s.open.get()).len() + s.saved_words.get(), 20);
                topology(list, 4);
                emit(0x80);
                emit(0x1000);
                assert_eq!(crate::native_trials::SYNC_SAVED.get(), 1);
                drain(list);
                emit(0x1000);
                drain(list);
                assert_eq!(crate::native_trials::SYNC_SAVED.get(), 1);
                if crate::native_trials::profile() {
                    assert_eq!(crate::native_trials::UAV_ELIGIBLE.get(), 5);
                    assert_eq!(crate::native_trials::UAV_ADJACENT.get(), 2);
                }
            }
            if crate::native_trials::options().transfer {
                let mut slot = [0u64; 16];
                let handle = slot.as_mut_ptr() as u64;
                let clear: extern "system" fn(This, u64, *const [f32; 4], u32, *const Rect) =
                    std::mem::transmute(*f.add(newer_slot(52)));
                let query: extern "system" fn(This, This, u32, u32) =
                    std::mem::transmute(*f.add(newer_slot(29)));
                crate::descriptor::create_rtv(null(), null(), &[1; 6], handle);
                let before = RtvRecord::words(crate::descriptor::rtv_record(handle));
                clear(list, handle, &[1., 0., 0., 1.], 0, null());
                crate::descriptor::create_rtv(null(), null(), &[2; 6], handle);
                assert_ne!(before, RtvRecord::words(crate::descriptor::rtv_record(handle)));
                query(list, null(), crate::query::TIMESTAMP, 9);
                let words = &*s.open.get();
                assert_eq!(&words[3..8], &before);
                assert_eq!(words.len() + s.saved_words.get(), 16);
                assert_eq!(words[1], 13);
                constant(list, 0, 9, 0);
                assert_eq!((&*s.open.get())[13], 0);
                drain(list);
                assert_eq!(crate::native_trials::TRANSFERS[1].load(Relaxed), 1);
                assert_eq!(crate::native_trials::TRANSFERS[2].load(Relaxed), 1);
            }
            topology(list, 4);
            for i in 0..250 { constant(list, 0, i, 0); }
            assert_eq!(super::super::with_recording(list, |_, s| {
                (s.recorded_constant(false,0,0),s.recorded_constant(false,0,1))
            }), Some((Some(249),Some(7))));
            constant(list, 0, 3, 0);
            submitted(&[list]);
            assert!((*s.open.get()).is_empty());
            assert_eq!(s.saved_words.get(), 0);
        }
        assert_eq!(released(list), 0);
        assert_eq!(allocator_release(allocator), 0);
    }
}
