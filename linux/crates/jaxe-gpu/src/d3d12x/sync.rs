use std::any::Any;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use jaxe_probe::{Condvar, Mutex};
use smallvec::SmallVec;

use crate::d3d12x::textures::RetileJob;
use crate::vk::NativeImage;

use crate::d3d12x::backend::{
    self, QueueKind, VK_ACCESS_2_MEMORY_READ_BIT, VK_ACCESS_2_MEMORY_WRITE_BIT,
    VK_IMAGE_LAYOUT_GENERAL, VK_NULL_HANDLE,
    VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
    VkCommandBuffer, VkCommandPool,
    VkImageMemoryBarrier2, VkImageSubresourceRange, VkMemoryBarrier2, VkResult,
    VkSemaphore,
};
use crate::d3d12x::backend::VkBuffer;

pub(crate) const GRAPHICS: usize = 0;
pub(crate) const LANES: usize =
    1 + crate::vk::context::MAX_FAMILY_QUEUES as usize + crate::vk::context::MAX_TRANSFER_QUEUES as usize;

static LAST: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];
type Lists = HashMap<VkCommandBuffer, Recording>;

const LIST_SHARDS: usize = 16;

#[repr(align(64))]
struct ListShard(Mutex<Lists>);

#[inline]
fn list_shard_index(cmd: VkCommandBuffer) -> usize {
    let h = (cmd as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((h >> 56) as usize) & (LIST_SHARDS - 1)
}

#[inline]
fn list_shard(cmd: VkCommandBuffer) -> jaxe_probe::MutexGuard<'static, Lists> {
    LISTS[list_shard_index(cmd)].0.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct RecentCloses {
    recent: [VecDeque<(u64, u64)>; LANES],
}

impl RecentCloses {
    fn submitted(&mut self, closed: u64, lane: usize, value: u64) {
        if closed == 0 || closed == RECORDING {
            return;
        }
        let recent = &mut self.recent[lane];
        if recent.len() == 256 {
            recent.pop_front();
        }
        recent.push_back((closed, value));
    }

    fn unconfirmed(&self, completed: Points) -> HashMap<u64, u16> {
        const { assert!(LANES <= u16::BITS as usize) }
        let mut mask = HashMap::new();
        for (lane, sent) in self.recent.iter().enumerate() {
            for &(closed, value) in sent {
                if value > completed[lane] {
                    *mask.entry(closed).or_default() |= 1 << lane;
                }
            }
        }
        mask
    }
}

static LISTS: std::sync::LazyLock<[ListShard; LIST_SHARDS]> =
    std::sync::LazyLock::new(|| std::array::from_fn(|_| ListShard(Mutex::new(HashMap::new()))));
static RECENT: std::sync::LazyLock<Mutex<RecentCloses>> = std::sync::LazyLock::new(Mutex::default);
static OPENED: AtomicU64 = AtomicU64::new(0);
static SEQ: AtomicU64 = AtomicU64::new(0);
const RECORDING: u64 = u64::MAX;
static RETIRED: Mutex<Vec<Retired>> = Mutex::new(Vec::new());
static RETIRED_COUNT: AtomicUsize = AtomicUsize::new(0);
static PENDING_SINCE: Mutex<Vec<PendingSince>> = Mutex::new(Vec::new());
static PENDING_SINCE_COUNT: AtomicUsize = AtomicUsize::new(0);
static IMAGES: Mutex<ImageWork> = Mutex::new(ImageWork { inits: Vec::new(), retiles: Vec::new() });
static IMAGES_PENDING: AtomicBool = AtomicBool::new(false);
static CLOCK_IN_FLIGHT: std::sync::LazyLock<ClockOrderTracker> =
    std::sync::LazyLock::new(ClockOrderTracker::new);
static RETIRING: AtomicU64 = AtomicU64::new(0);
pub(crate) type Points = [u64; LANES];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Marked {
    pub at: u64,
    pub value: u64,
    pub wide: bool,
}

#[derive(Default)]
pub(super) struct Dependencies {
    pub(super) marks: Vec<Marked>,
    pub(super) gpu_wait: bool,
}

/// One recording of a command buffer, from its first use until its list lets it go (`abandon_list`) or its allocator takes the
/// buffer back (`discarded`): what must outlive it on the card and where its submissions stand. It ends in one step under the
/// lists' lock with everything else kept by its handle, so a handle recorded again never loses its state to the one before.
#[derive(Default)]
struct Recording {
    /// Tells it from any other recording its handle had or will have.
    id: u64,
    /// When it was last `opened`; 0 while things were only attached to a handle never opened.
    turn: u64,
    list_start: u64,
    /// `RECORDING` until `closed`.
    closed: u64,
    scratch: Option<crate::host_rt::ListScratch>,
    dependencies: Dependencies,
    after: Vec<RetileJob>,
    things: Vec<Box<dyn Any + Send>>,
    pending: usize,
    sent: Points,
    /// Let go while submissions of it were queued, by its list (`Some(false)`) or by its allocator (`Some(true)`): the last of
    /// them ends it.
    gone: Option<bool>,
}

impl Recording {
    fn queued(&self) -> bool {
        self.pending != 0
    }
}

/// The recording `cmd` names; a handle this module was not told of gets one that was never opened.
fn attached(lists: &mut Lists, cmd: VkCommandBuffer) -> &mut Recording {
    let list = lists.entry(cmd).or_default();
    if list.id == 0 { list.id = OPENED.fetch_add(1, Ordering::AcqRel) + 1; }
    list
}

struct Retired {
    points: [u64; LANES],
    _thing: Box<dyn Any + Send>,
}

struct PendingSince {
    born: u64,
    max_turn: u64,
    thing: Box<dyn Any + Send>,
}

struct RetireGuard<T>(T);

impl<T> Drop for RetireGuard<T> {
    fn drop(&mut self) {
        RETIRING.fetch_sub(1, Ordering::Relaxed);
    }
}

struct OpenSnapshot {
    watermark: u64,
    entries: Vec<(u64, u64)>,
}

impl OpenSnapshot {
    fn build(entries: &mut [(u64, u64)]) {
        entries.sort_unstable_by_key(|&(turn, _)| turn);
        let mut max_closed = 0u64;
        for &mut (_, ref mut closed) in entries.iter_mut() {
            max_closed = max_closed.max(*closed);
            *closed = max_closed;
        }
    }

    fn is_clear(&self, born: u64, max_turn: u64) -> bool {
        if max_turn > self.watermark {
            return false;
        }
        let idx = self.entries.partition_point(|&(turn, _)| turn <= max_turn);
        idx == 0 || self.entries[idx - 1].1 <= born
    }
}

struct ImageInit {
    image: Arc<NativeImage>,
    zero: bool,
}

impl ImageInit {
    fn layers(&self) -> u32 {
        let d = &self.image.desc;
        if d.image_type == crate::vk::ffi::VK_IMAGE_TYPE_3D { 1 } else { d.array_layers.max(1) }
    }
}

#[derive(Default)]
struct ImageWork {
    inits: Vec<ImageInit>,
    retiles: Vec<RetileJob>,
}

impl ImageWork {
    fn is_empty(&self) -> bool {
        self.inits.is_empty() && self.retiles.is_empty()
    }

    fn needs_graphics(&self) -> bool {
        self.inits.iter().any(|i| i.zero && i.image.format_info.is_depth_stencil())
    }

    fn put_back(self) {
        if self.is_empty() {
            return;
        }
        let mut pending = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
        IMAGES_PENDING.store(true, Ordering::Release);
        clear_urgent_init_pending(&self.inits);
        pending.inits.extend(self.inits);
        pending.retiles.extend(self.retiles);
    }

    fn urgent(&mut self, job: RetileJob) {
        self.inits.push(ImageInit { image: job.image.clone(), zero: false });
        self.retiles.push(job);
    }
}

struct LaneState {
    sem: VkSemaphore,
    lock: Mutex<u64>,
    /// Highest timeline value claimed by a submission currently inside or finished with `vkQueueSubmit2`.
    /// Written under `lock` before `vkQueueSubmit2` so `active_lane_points` can observe in-flight submits
    /// without blocking on `lock` while `vkQueueSubmit2` sleeps in the kernel.
    claimed: AtomicU64,
    completed: AtomicU64,
    waited_prologue: AtomicU64,
    /// The last prologue this lane ran itself, written under `lock`: what the lane is sent next is behind it, and behind every
    /// prologue before it, by the queue's own order.
    own_prologue: AtomicU64,
}

#[cfg(debug_assertions)]
thread_local! {
    static LANES_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct LaneHold<'a>(jaxe_probe::MutexGuard<'a, u64>);

impl LaneState {
    fn new(sem: VkSemaphore, last: u64) -> Self {
        Self {
            sem,
            lock: Mutex::new(last),
            claimed: AtomicU64::new(last),
            completed: AtomicU64::new(0),
            waited_prologue: AtomicU64::new(0),
            own_prologue: AtomicU64::new(0),
        }
    }

    /// Whether a barrier does for a wait for the prologue at `point`. A wait for work of the same queue makes the kernel empty the
    /// card before it starts the submission.
    fn ran_prologue(&self, point: u64) -> bool {
        point != 0 && point <= self.own_prologue.load(Ordering::Acquire)
    }

    fn confirm(&self, value: u64) {
        if value > self.completed.load(Ordering::Relaxed) {
            self.completed.fetch_max(value, Ordering::Release);
        }
    }

    fn read(&self, vk: &backend::VkBackend) -> Result<u64, VkResult> {
        let value = vk.semaphore_read(self.sem)?;
        self.confirm(value);
        Ok(value)
    }

    fn through(&self, vk: &backend::VkBackend, point: u64) -> u64 {
        let done = self.completed.load(Ordering::Acquire);
        if done >= point { done } else { self.read(vk).unwrap_or(done) }
    }

    fn hold(&self) -> LaneHold<'_> {
        let held = LaneHold(self.lock.lock().unwrap_or_else(|e| e.into_inner()));
        #[cfg(debug_assertions)]
        LANES_HELD.with(|n| n.set(n.get() + 1));
        held
    }
}

impl std::ops::Deref for LaneHold<'_> {
    type Target = u64;

    fn deref(&self) -> &u64 {
        &self.0
    }
}

impl std::ops::DerefMut for LaneHold<'_> {
    fn deref_mut(&mut self) -> &mut u64 {
        &mut self.0
    }
}

impl Drop for LaneHold<'_> {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        LANES_HELD.with(|n| n.set(n.get() - 1));
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static PROLOGUE_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn holds_submit_locks() -> bool {
    #[cfg(debug_assertions)]
    {
        LANES_HELD.with(|n| n.get() > 0) || PROLOGUE_HELD.with(|h| h.get())
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

struct PrologueState {
    last: u64,
    lanes: [Commands; LANES],
}

/// Lock order (strictly acyclic):
///   `PROLOGUE` (`clocks.prologue`) -> single `clocks.lanes[l].lock` -> `VkQueueHandle::lock` -> leaf locks.
#[derive(Default)]
struct Commands {
    pool: VkCommandPool,
    spare: Vec<(VkCommandBuffer, u64)>,
}

pub(super) struct Clocks {
    lanes: Vec<LaneState>,
    prologue_sem: VkSemaphore,
    readable: Option<VkSemaphore>,
    readable_at: AtomicU64,
    graphics_read: AtomicU64,
    prologue: Mutex<PrologueState>,
    urgent_pool: Mutex<Commands>,
    prologue_failure: OnceLock<VkResult>,
    queues: Mutex<[u32; LANES]>,
}

struct PrologueGuard {
    guard: jaxe_probe::MutexGuard<'static, PrologueState>,
}

impl Drop for PrologueGuard {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        PROLOGUE_HELD.with(|h| h.set(false));
    }
}

impl std::ops::Deref for PrologueGuard {
    type Target = PrologueState;
    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl std::ops::DerefMut for PrologueGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

impl Clocks {
    pub(super) fn new(ctx: &crate::vk::VkContext) -> Result<Self, crate::vk::VkError> {
        let count = ctx.lanes().len().clamp(1, LANES);
        let mut lanes = Vec::with_capacity(count);
        let prologue_sem = loop {
            match ctx.create_timeline_semaphore(0) {
                Ok(sem) if lanes.len() == count => break sem,
                Ok(sem) => lanes.push(LaneState::new(sem, 0)),
                Err(e) => {
                    for lane in lanes {
                        ctx.destroy_semaphore(lane.sem);
                    }
                    return Err(e);
                }
            }
        };
        Ok(Self {
            lanes,
            prologue_sem,
            readable: ctx.host().gfx11_0().then(|| ctx.create_timeline_semaphore(0).ok()).flatten(),
            readable_at: AtomicU64::new(0),
            graphics_read: AtomicU64::new(0),
            prologue: Mutex::new(PrologueState { last: 0, lanes: std::array::from_fn(|_| Commands::default()) }),
            urgent_pool: Mutex::new(Commands::default()),
            prologue_failure: OnceLock::new(),
            queues: Mutex::new([0; LANES]),
        })
    }

    fn lock_prologue(&'static self) -> PrologueGuard {
        let guard = self.prologue.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(debug_assertions)]
        PROLOGUE_HELD.with(|h| h.set(true));
        PrologueGuard { guard }
    }
}

unsafe impl Send for Clocks {}
unsafe impl Sync for Clocks {}

static PROLOGUE_LAST: AtomicU64 = AtomicU64::new(0);
static PROLOGUE_DONE: AtomicU64 = AtomicU64::new(0);
static MOVER_LOCK: Mutex<()> = Mutex::new(());

fn clocks() -> Option<&'static Clocks> {
    Some(&backend::get()?.clocks)
}

fn active_lanes() -> &'static [LaneState] {
    backend::initialized().map_or(&[], |vk| &vk.clocks.lanes)
}

fn prologue_wait_needed(point: u64, cached_done: &AtomicU64, read: impl FnOnce() -> u64) -> bool {
    if point == 0 || cached_done.load(Ordering::Acquire) >= point {
        return false;
    }
    let done = read();
    if done != 0 {
        cached_done.fetch_max(done, Ordering::Release);
    }
    done < point
}

fn prologue_pending(vk: &backend::VkBackend, sem: VkSemaphore, point: u64) -> bool {
    prologue_wait_needed(point, &PROLOGUE_DONE, || vk.semaphore_read(sem).unwrap_or(0))
}

fn enqueue_image(image: Arc<NativeImage>, zero: bool) {
    let mut work = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
    work.inits.push(ImageInit { image, zero });
    IMAGES_PENDING.store(true, Ordering::Release);
}

pub(crate) fn init_image(image: Arc<NativeImage>) {
    enqueue_image(image, false);
}

pub(crate) fn zero_image(image: Arc<NativeImage>) {
    enqueue_image(image, true);
}

fn take_images() -> ImageWork {
    if !IMAGES_PENDING.load(Ordering::Acquire) {
        return ImageWork::default();
    }
    let mut work = IMAGES.lock().unwrap_or_else(|e| e.into_inner());
    IMAGES_PENDING.store(false, Ordering::Release);
    std::mem::take(&mut *work)
}

// Image init must precede any retile: urgent worker clears this right after publishing `URGENT_LAST` (before GPU completion) because later prologues wait on that point; stolen inits order in their own prologue and failure paths also clear it.
fn clear_urgent_init_pending(inits: &[ImageInit]) {
    for init in inits {
        if init.image.urgent_init_pending() {
            init.image.set_urgent_init_pending(false);
        }
    }
}

fn zero_buffer() -> Option<backend::VkBuffer> {
    static BUFFER: OnceLock<Option<crate::vk::VkBufferAlloc>> = OnceLock::new();
    BUFFER
        .get_or_init(|| {
            let alloc = backend::get()?
                .ctx
                .create_shared_buffer(
                    ZERO_BYTES,
                    crate::vk::ffi::VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
                    crate::vk::ffi::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | crate::vk::ffi::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                    false,
                )
                .ok()?;
            if alloc.mapped.is_null() {
                return None;
            }
            unsafe { std::ptr::write_bytes(alloc.mapped, 0, ZERO_BYTES as usize) };
            Some(alloc)
        })
        .as_ref()
        .map(|a| a.buffer)
}

const ZERO_BYTES: u64 = 4096;

fn record_zeros(vk: &backend::VkBackend, cmd: VkCommandBuffer, inits: &[ImageInit]) {
    let mut zeros = inits.iter().filter(|i| i.zero).peekable();
    if zeros.peek().is_none() {
        return;
    }
    let Some(buffer) = zero_buffer() else { return };
    for init in zeros {
        let image = &init.image;
        let info = &image.format_info;
        let d = &image.desc;
        let layers = init.layers();
        let block = info.block_dim.max(1);
        let texels = u64::from(d.width.div_ceil(block)) * u64::from(d.height.div_ceil(block)) * u64::from(d.depth.max(1));
        if texels * u64::from(layers) * u64::from(info.element_bytes.max(4)) > ZERO_BYTES {
            continue;
        }
        let aspects = info.aspect_mask();
        let regions: SmallVec<[_; 2]> = [backend::VK_IMAGE_ASPECT_COLOR_BIT, backend::VK_IMAGE_ASPECT_DEPTH_BIT, backend::VK_IMAGE_ASPECT_STENCIL_BIT]
            .into_iter()
            .filter(|&aspect| aspects & aspect != 0)
            .map(|aspect| {
                let sub = backend::VkImageSubresourceLayers {
                    layerCount: layers,
                    ..backend::VkImageSubresourceLayers::single(aspect, 0, 0)
                };
                crate::vk::ffi::VkBufferImageCopy2::packed(0, sub, [d.width, d.height, d.depth.max(1)])
            })
            .collect();
        unsafe { vk.ctx.buffer_to_image(cmd, buffer, (image.image, VK_IMAGE_LAYOUT_GENERAL), &regions) };
    }
}

pub(crate) fn opened(cmd: VkCommandBuffer) -> u64 {
    opened_in(cmd, None)
}

pub(super) fn opened_in(cmd: VkCommandBuffer, list_start: Option<u64>) -> u64 {
    if cmd == 0 {
        return 0;
    }
    let mut shard = list_shard(cmd);
    let turn = OPENED.fetch_add(1, Ordering::AcqRel) + 1;
    let list = shard.entry(cmd).or_default();
    if list.id == 0 { list.id = turn; }
    list.turn = turn;
    list.list_start = list_start.unwrap_or(turn);
    list.closed = RECORDING;
    let before = list.scratch.take();
    drop(shard);
    drop(before);
    turn
}

pub(crate) fn closed(cmd: VkCommandBuffer) -> u64 {
    if cmd == 0 {
        return 0;
    }
    let (closed, scratch) = {
        let mut shard = list_shard(cmd);
        let Some(list) = shard.get_mut(&cmd).filter(|l| l.turn != 0) else {
            return 0;
        };
        list.closed = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
        (list.closed, list.scratch.take())
    };
    drop(scratch);
    closed
}

pub(crate) fn take_scratch(cmd: VkCommandBuffer) -> (u64, Option<crate::host_rt::ListScratch>) {
    if cmd == 0 {
        return (0, None);
    }
    list_shard(cmd).get_mut(&cmd).filter(|l| l.closed == RECORDING).map_or((0, None), |l| (l.turn, l.scratch.take()))
}

pub(crate) fn keep_scratch(cmd: VkCommandBuffer, turn: u64, scratch: crate::host_rt::ListScratch) {
    let refused = match list_shard(cmd).get_mut(&cmd) {
        Some(l) if l.turn == turn && l.closed == RECORDING => l.scratch.replace(scratch),
        _ => Some(scratch),
    };
    drop(refused);
}

pub(crate) fn turn(cmd: VkCommandBuffer) -> u64 {
    list_shard(cmd).get(&cmd).map_or(0, |l| l.turn)
}

pub(crate) fn now() -> u64 {
    SEQ.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn abandoned(cmd: VkCommandBuffer, turn: u64) {
    abandon_list(&mut vec![(cmd, turn)]);
}

pub(super) fn abandon_list(recordings: &mut Vec<(VkCommandBuffer, u64)>) {
    if recordings.is_empty() {
        return;
    }
    #[cfg(test)]
    before_end();
    let mut readbacks = Vec::new();
    let mut ended = Vec::new();
    for (cmd, turn) in recordings.drain(..) {
        {
            let mut shard = list_shard(cmd);
            match shard.get_mut(&cmd).filter(|l| l.turn == turn) {
                Some(list) if list.queued() => {
                    list.gone.get_or_insert(false);
                }
                Some(_) => {
                    let (rb, list) = remove_cmd(&mut shard, cmd, false);
                    readbacks.push(rb);
                    if let Some(list) = list {
                        ended.push(list);
                    }
                }
                None => {}
            }
        }
        #[cfg(test)]
        between_shards();
    }
    if !readbacks.is_empty() || !ended.is_empty() {
        let_go_many(readbacks, ended);
    }
}

#[derive(Default)]
pub(super) struct Batch {
    cmds: Vec<VkCommandBuffer>,
    recordings: SmallVec<[(u64, u64); 2]>,
    sent: Option<(usize, u64)>,
}

impl From<Vec<VkCommandBuffer>> for Batch {
    fn from(cmds: Vec<VkCommandBuffer>) -> Self {
        Self { cmds, recordings: SmallVec::new(), sent: None }
    }
}

impl Batch {
    pub(super) fn push_barrier(&mut self, cmd: VkCommandBuffer) {
        if !self.recordings.is_empty() {
            self.recordings.push((0, 0));
        }
        self.cmds.push(cmd);
    }

    pub(super) fn extend(&mut self, mut other: Batch) {
        if !self.recordings.is_empty() && other.recordings.is_empty() && !other.cmds.is_empty() {
            self.recordings.resize(self.cmds.len() + other.cmds.len(), (0, 0));
        } else if self.recordings.is_empty() && !other.recordings.is_empty() {
            self.recordings.resize(self.cmds.len(), (0, 0));
            self.recordings.extend(other.recordings.drain(..));
        } else {
            self.recordings.extend(other.recordings.drain(..));
        }
        self.cmds.append(&mut other.cmds);
    }
}

impl std::ops::Deref for Batch {
    type Target = [VkCommandBuffer];

    fn deref(&self) -> &Self::Target {
        &self.cmds
    }
}

#[cfg(test)]
pub(super) fn deferred(cmds: &[VkCommandBuffer]) -> Batch {
    let mut batch = Batch::from(cmds.to_vec());
    defer_batches([(&mut batch, &mut Dependencies::default())]);
    batch
}

pub(super) fn defer_batches<'a>(batches: impl IntoIterator<Item = (&'a mut Batch, &'a mut Dependencies)>) {
    for (batch, dependencies) in batches {
        for &cmd in &batch.cmds {
            let mut shard = list_shard(cmd);
            let list = attached(&mut shard, cmd);
            list.pending += 1;
            batch.recordings.push((list.id, list.closed));
            dependencies.gpu_wait |= list.dependencies.gpu_wait;
            dependencies.marks.extend_from_slice(&list.dependencies.marks);
        }
    }
}

pub(crate) fn hold<T: Send + 'static>(cmd: VkCommandBuffer, thing: T) {
    if cmd == 0 {
        retire_since(thing, now());
        return;
    }
    let thing = Box::new(thing);
    attached(&mut list_shard(cmd), cmd).things.push(thing);
}

pub(super) fn unconfirmed_closes() -> HashMap<u64, u16> {
    let lanes = active_lanes();
    let Ok(recent) = RECENT.try_lock() else { return Default::default() };
    recent.unconfirmed(std::array::from_fn(|i| {
        lanes.get(i).map_or(u64::MAX, |lane| lane.completed.load(Ordering::Acquire))
    }))
}

pub(crate) fn progress(execution: &mut jaxe_core::diagnostics::gpu::Execution) {
    use jaxe_core::diagnostics::gpu::{LANES as TOLD, Lane, Queue};
    execution.recordings = OPENED.load(Ordering::Relaxed);
    let retiring = RETIRED_COUNT.load(Ordering::Relaxed) + PENDING_SINCE_COUNT.load(Ordering::Relaxed);
    execution.retiring = retiring.min(u32::MAX as usize) as u32;
    let Some(vk) = backend::initialized() else {
        return;
    };
    for lane in 0..vk.lanes().clamp(1, LANES).min(TOLD) {
        let family = vk.lane_family(lane);
        let queue = if family == vk.graphics_family {
            Queue::Graphics
        } else if family == vk.transfer_family {
            Queue::Transfer
        } else if family == vk.compute_family {
            Queue::Compute
        } else {
            Queue::Other
        };
        let clock = vk.clocks.lanes.get(lane);
        execution.lanes.push(Lane {
            queue,
            submitted: clock.map_or_else(|| LAST[lane].load(Ordering::Acquire), |clock| clock.claimed.load(Ordering::Acquire)),
            completed: clock.map(|clock| clock.read(vk).unwrap_or_else(|_| clock.completed.load(Ordering::Acquire))),
        });
    }
}

pub(crate) fn lane_reached(lane: usize) -> Option<Result<u64, VkResult>> {
    let vk = backend::initialized()?;
    Some(vk.clocks.lanes.get(lane)?.read(vk))
}

pub(crate) fn retile_after(cmd: VkCommandBuffer, jobs: Vec<RetileJob>) {
    if cmd != 0 && !jobs.is_empty() {
        attached(&mut list_shard(cmd), cmd).after.extend(jobs);
    }
}

pub(crate) fn marked(cmd: VkCommandBuffer, mark: Marked) {
    if cmd != 0 {
        attached(&mut list_shard(cmd), cmd).dependencies.marks.push(mark);
    }
}

pub(crate) fn gpu_wait(cmd: VkCommandBuffer) {
    if cmd != 0 {
        attached(&mut list_shard(cmd), cmd).dependencies.gpu_wait = true;
    }
}

struct ClockOrderEntry {
    generation: u64,
    points: [u64; LANES],
    submitting: usize,
}

struct ClockOrderState {
    next_gen: u64,
    map: HashMap<VkCommandBuffer, ClockOrderEntry>,
}

struct ClockOrderTracker {
    state: std::sync::Mutex<ClockOrderState>,
    len: AtomicUsize,
    cv: std::sync::Condvar,
}

impl ClockOrderTracker {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(ClockOrderState {
                next_gen: 1,
                map: HashMap::new(),
            }),
            len: AtomicUsize::new(0),
            cv: std::sync::Condvar::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len.load(Ordering::Acquire) == 0
    }

    fn record(&self, cmd: VkCommandBuffer) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.map.contains_key(&cmd) {
            let generation = state.next_gen;
            state.next_gen = generation.wrapping_add(1).max(1);
            state.map.insert(
                cmd,
                ClockOrderEntry {
                    generation,
                    points: [0; LANES],
                    submitting: 0,
                },
            );
            self.len.store(state.map.len(), Ordering::Release);
        }
    }

    fn remove(&self, cmds: &[VkCommandBuffer]) {
        if self.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut wake = false;
        let before = state.map.len();
        for c in cmds {
            if let Some(entry) = state.map.remove(c) {
                wake |= entry.submitting != 0;
            }
        }
        if state.map.len() != before {
            self.len.store(state.map.len(), Ordering::Release);
        }
        drop(state);
        if wake {
            self.cv.notify_all();
        }
    }

    fn begin(
        &self,
        cmds: &[VkCommandBuffer],
        lane: usize,
    ) -> ([u64; LANES], Vec<(VkCommandBuffer, u64)>) {
        self.begin_with_on_wait(cmds, lane, || {})
    }

    fn begin_with_on_wait(
        &self,
        cmds: &[VkCommandBuffer],
        lane: usize,
        mut on_wait: impl FnMut(),
    ) -> ([u64; LANES], Vec<(VkCommandBuffer, u64)>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let busy = cmds
                .iter()
                .any(|c| state.map.get(c).is_some_and(|e| e.submitting > 0));
            if !busy {
                break;
            }
            on_wait();
            state = self.cv.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        let mut waits = [0u64; LANES];
        let mut held = Vec::new();
        for &cmd in cmds {
            let Some(entry) = state.map.get_mut(&cmd) else {
                continue;
            };
            if entry.submitting != 0 {
                continue;
            }
            for (other, &pt) in entry.points.iter().enumerate() {
                if other != lane && pt > waits[other] {
                    waits[other] = pt;
                }
            }
            entry.submitting += 1;
            held.push((cmd, entry.generation));
        }
        (waits, held)
    }

    fn finish(&self, held: &[(VkCommandBuffer, u64)], lane: usize, value: u64, ok: bool) {
        if held.is_empty() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for &(cmd, generation) in held {
            if let Some(entry) = state.map.get_mut(&cmd)
                && entry.generation == generation
            {
                entry.submitting = entry.submitting.saturating_sub(1);
                if ok {
                    entry.points[lane] = entry.points[lane].max(value);
                }
            }
        }
        drop(state);
        self.cv.notify_all();
    }
}

pub(crate) fn clock_query_recorded(cmd: VkCommandBuffer) {
    if cmd != 0 {
        CLOCK_IN_FLIGHT.record(cmd);
    }
}

#[cfg(test)]
fn marks_in(cmds: &[VkCommandBuffer]) -> Vec<Marked> {
    let mut out = Vec::new();
    for &c in cmds {
        if let Some(l) = list_shard(c).get(&c) {
            out.extend_from_slice(&l.dependencies.marks);
        }
    }
    out
}

fn retiles_after(cmds: &[VkCommandBuffer]) -> Vec<RetileJob> {
    let mut out = Vec::new();
    for &c in cmds {
        if let Some(l) = list_shard(c).get(&c) {
            out.extend(l.after.iter().cloned());
        }
    }
    out
}

#[cfg(test)]
pub(crate) fn discarded(cmds: &[VkCommandBuffer]) {
    let (readbacks, ended) = end_sharded(cmds, true);
    let_go_many(readbacks, ended);
}

pub(super) fn recycle<T: Send + Sync + 'static>(cmds: &[VkCommandBuffer], take: impl FnOnce() -> T) -> bool {
    if cmds.is_empty() {
        return true;
    }
    let mut mask = 0u16;
    for &cmd in cmds {
        mask |= 1u16 << list_shard_index(cmd);
    }
    // Lock distinct shards in ascending index order to preserve atomic recycle semantics without deadlock.
    let mut guards: [Option<jaxe_probe::MutexGuard<'static, Lists>>; LIST_SHARDS] =
        std::array::from_fn(|i| ((mask & (1u16 << i)) != 0).then(|| LISTS[i].0.lock().unwrap_or_else(|e| e.into_inner())));
    let ready = cmds.iter().filter_map(|c| guards[list_shard_index(*c)].as_ref().unwrap().get(c))
        .all(|l| !l.queued() && confirmed(&l.sent));
    let (to_end, ended_lists) = if ready {
        let mut ended = Vec::new();
        for &cmd in cmds {
            if let Some(list) = remove_one(guards[list_shard_index(cmd)].as_mut().unwrap(), cmd, true) {
                ended.push(list);
            }
        }
        (SmallVec::<[VkCommandBuffer; 8]>::from_slice(cmds), ended)
    } else {
        let batch = Arc::new(take());
        let mut immediate = SmallVec::<[VkCommandBuffer; 8]>::new();
        let mut ended = Vec::new();
        for &cmd in cmds {
            let shard = guards[list_shard_index(cmd)].as_mut().unwrap();
            if let Some(list) = shard.get_mut(&cmd) {
                list.things.push(Box::new(batch.clone()));
                if list.queued() {
                    list.gone = Some(true);
                    continue;
                }
            }
            if let Some(list) = remove_one(shard, cmd, true) {
                ended.push(list);
            }
            immediate.push(cmd);
        }
        (immediate, ended)
    };
    let readbacks = super::readback::take_discarded_cmds(&to_end);
    CLOCK_IN_FLIGHT.remove(&to_end);
    drop(guards);
    let_go((readbacks, ended_lists));
    ready
}

#[cfg(test)]
thread_local! {
    static BEFORE_END: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static BETWEEN_SHARDS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static BEFORE_SNAPSHOT_SHARD: std::cell::RefCell<Option<Box<dyn FnMut(usize)>>> = const { std::cell::RefCell::new(None) };
}

/// Where a test has the handles of recordings about to end handed out again.
#[cfg(test)]
fn before_end() {
    if let Some(before) = BEFORE_END.with(|hook| hook.borrow_mut().take()) {
        before();
    }
}

/// Where a test interleaves handle reuse after one shard unlocks and before the next shard is visited.
#[cfg(test)]
fn between_shards() {
    if let Some(hook) = BETWEEN_SHARDS.with(|hook| hook.borrow_mut().take()) {
        hook();
    }
}

/// Where a test observes or interleaves work right before `snapshot_open` locks shard `i`.
#[cfg(test)]
fn before_snapshot_shard(shard: usize) {
    BEFORE_SNAPSHOT_SHARD.with(|hook| {
        if let Some(f) = hook.borrow_mut().as_mut() {
            f(shard);
        }
    });
}

type Ended = (super::readback::DiscardedReadbacks, Vec<Recording>);

fn remove_one(lists: &mut Lists, cmd: VkCommandBuffer, discard: bool) -> Option<Recording> {
    let list = lists.remove(&cmd)?;
    if !discard && list.sent != [0; LANES] {
        lists.insert(cmd, Recording { sent: list.sent, ..Recording::default() });
    }
    Some(list)
}

/// Removes a recording and its handle-keyed readback and clock state while its shard lock is held
/// so another thread cannot reopen `cmd` before cleanup removes the old handle-keyed entries.
fn remove_cmd(
    lists: &mut Lists,
    cmd: VkCommandBuffer,
    discard: bool,
) -> (super::readback::DiscardedReadbacks, Option<Recording>) {
    let list = remove_one(lists, cmd, discard);
    let readbacks = super::readback::take_discarded_cmds(&[cmd]);
    CLOCK_IN_FLIGHT.remove(&[cmd]);
    (readbacks, list)
}

#[cfg(test)]
fn end_sharded(cmds: &[VkCommandBuffer], discard: bool) -> (Vec<super::readback::DiscardedReadbacks>, Vec<Recording>) {
    let mut readbacks = Vec::with_capacity(cmds.len());
    let mut ended = Vec::with_capacity(cmds.len());
    for &cmd in cmds {
        let mut shard = list_shard(cmd);
        let (rb, list) = remove_cmd(&mut shard, cmd, discard);
        readbacks.push(rb);
        if let Some(list) = list {
            ended.push(list);
        }
    }
    (readbacks, ended)
}

fn confirmed(points: &Points) -> bool {
    let lanes = active_lanes();
    points.iter().enumerate().all(|(k, &v)| {
        v == 0 || lanes.get(k).is_some_and(|l| l.completed.load(Ordering::Acquire) >= v)
    })
}

fn extend_points(dst: &mut Points, src: &Points) {
    for (p, &v) in dst.iter_mut().zip(src) {
        *p = (*p).max(v);
    }
}

fn let_go((readbacks, ended): Ended) {
    drop(readbacks);
    let_go_lists(ended);
}

fn let_go_many(readbacks: Vec<super::readback::DiscardedReadbacks>, ended: Vec<Recording>) {
    drop(readbacks);
    let_go_lists(ended);
}

fn let_go_lists(ended: Vec<Recording>) {
    let mut points = [0; LANES];
    let mut held = Vec::new();
    for list in ended {
        if !list.things.is_empty() {
            extend_points(&mut points, &list.sent);
            held.push(list.things);
        }
    }
    if !held.is_empty() && !confirmed(&points) {
        push_retired(Retired { points, _thing: Box::new(held) });
    }
}

impl Recording {
    fn submitted(&mut self, lane: usize, value: u64) -> Option<Points> {
        let before = (self.sent[lane] == 0 && self.sent != [0; LANES]).then_some(self.sent);
        self.sent[lane] = self.sent[lane].max(value);
        before
    }
}

fn unfinished_elsewhere(
    before: &[u64; LANES],
    lane: usize,
    reached: impl Fn(usize) -> u64,
) -> Vec<(usize, u64, u64)> {
    before
        .iter()
        .enumerate()
        .filter(|&(l, &point)| l != lane && point != 0)
        .filter_map(|(l, &point)| {
            let at = reached(l);
            (at < point).then_some((l, point, at))
        })
        .collect()
}

static TWO_LANES: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];

fn two_lanes_told() -> bool {
    TWO_LANES.iter().all(std::sync::Once::is_completed)
}

fn two_lanes(
    cmd: VkCommandBuffer,
    (lane, value): (usize, u64),
    before: &[u64; LANES],
    unfinished: impl FnOnce() -> Vec<(usize, u64, u64)>,
) {
    TWO_LANES[0].call_once(|| {
        let others: Vec<(usize, u64)> = before
            .iter()
            .enumerate()
            .filter(|&(l, &point)| l != lane && point != 0)
            .map(|(l, &point)| (l, point))
            .collect();
        tracing::warn!(
            cmd = format_args!("{cmd:#x}"),
            lane,
            value,
            ?others,
            "a command buffer was sent on a second lane while it held a point on another (lane, point): its completion waits for every lane it was sent on (cmds_on_two_lanes)"
        );
    });
    if TWO_LANES[1].is_completed() {
        return;
    }
    let unfinished = unfinished();
    if !unfinished.is_empty() {
        TWO_LANES[1].call_once(|| {
            tracing::warn!(
                cmd = format_args!("{cmd:#x}"),
                lane,
                value,
                ?unfinished,
                "a command buffer was sent on a second lane before the card reached its point on another (lane, point, reached): one point per buffer would have lost that one (cmds_on_two_lanes_unfinished)"
            );
        });
    }
}

#[cfg(test)]
fn passed_points(cmds: &[VkCommandBuffer]) -> Result<Points, ()> {
    let mut last = [0; LANES];
    for &c in cmds {
        if let Some(list) = list_shard(c).get(&c) {
            if list.pending > 0 {
                return Err(());
            }
            extend_points(&mut last, &list.sent);
        }
    }
    Ok(last)
}

/// Keeps `thing` until the card has passed every submission sent so far, those inside `vkQueueSubmit2` now included; for what no
/// list still recording can name (`retire_since` waits for those too).
pub(crate) fn retire_submitted<T: Send + 'static>(thing: T) {
    let points = match clocks() {
        Some(clocks) => active_lane_points(&clocks.lanes),
        None => std::array::from_fn(|k| LAST[k].load(Ordering::Acquire)),
    };
    push_retired(Retired {
        points,
        _thing: Box::new(thing),
    });
}

fn push_retired(item: Retired) {
    let was_empty = {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = retired.is_empty();
        retired.push(item);
        RETIRED_COUNT.store(retired.len(), Ordering::SeqCst);
        was_empty
    };
    if was_empty {
        wake_reaper();
    }
}

/// Reads `lane.claimed` lock-free so simulation and `jaxe-retire` never stall behind a blocked
/// `vkQueueSubmit2`.
fn active_lane_points(lanes: &[LaneState]) -> [u64; LANES] {
    std::array::from_fn(|k| match lanes.get(k) {
        Some(lane) => lane.claimed.load(Ordering::Acquire),
        None => LAST[k].load(Ordering::Acquire),
    })
}

pub(crate) fn lanes_stopped(then: &mut dyn FnMut(&[(VkSemaphore, u64)])) -> Result<(), VkResult> {
    #[cfg(debug_assertions)]
    assert!(LANES_HELD.get() == 0, "lanes_stopped takes every lane's submit lock, and this thread holds one");
    stopped(active_lanes(), then);
    Ok(())
}

fn stopped(lanes: &[LaneState], then: &mut dyn FnMut(&[(VkSemaphore, u64)])) {
    let held: Vec<_> = lanes.iter().map(LaneState::hold).collect();
    let points: Vec<(VkSemaphore, u64)> =
        lanes.iter().zip(&held).filter(|&(_, last)| **last != 0).map(|(lane, last)| (lane.sem, **last)).collect();
    then(&points);
}

#[derive(Clone, Copy)]
pub(crate) struct QueuedFeed {
    pub given: Option<u64>,
    pub covered: u64,
}

impl QueuedFeed {
    fn for_submission(mut self, inline_prologue: bool) -> Self {
        // Retiles picked up after enqueue may read RAM written after the covering scan.
        if inline_prologue {
            self.given = None;
        }
        self
    }
}

/// A covered read keeps the standing waits. Release the lane before waiting for ring space.
fn hold_lane_for_feed<'a>(
    lane: &'a LaneState,
    needs_feed: bool,
    queued: Option<(QueuedFeed, &Mutex<crate::vk::arena::FeedState>)>,
    card_waits: &dyn Fn() -> Result<crate::vk::provider::CardWaits, VkResult>,
    standing_waits: &dyn Fn() -> Vec<(VkSemaphore, u64)>,
    wait_card: &dyn Fn(VkSemaphore, u64) -> Result<(), VkResult>,
) -> Result<(LaneHold<'a>, Vec<(VkSemaphore, u64)>), VkResult> {
    if !needs_feed {
        let guard = lane.hold();
        return Ok((guard, standing_waits()));
    }
    loop {
        let guard = lane.hold();
        let scan = if let Some((batch, coverage)) = queued {
            let state = coverage.lock().unwrap_or_else(|e| e.into_inner());
            let Some(generation) = state.begin(batch.given) else {
                return Ok((guard, standing_waits()));
            };
            Some((batch.covered, coverage, generation))
        } else {
            None
        };
        match card_waits()? {
            crate::vk::provider::CardWaits::Ready(waits) => {
                if let Some((covered, coverage, generation)) = scan {
                    coverage.lock().unwrap_or_else(|e| e.into_inner()).ready(generation, covered);
                }
                return Ok((guard, waits));
            }
            crate::vk::provider::CardWaits::Wait(sem, val) => {
                drop(guard);
                wait_card(sem, val)?;
            }
        }
    }
}

/// A submission reads title memory when it records commands (including an inserted A8 copy) or presents an image composed from it.
fn submission_reads_title(cmds: &[VkCommandBuffer], present: bool) -> bool {
    !cmds.is_empty() || present
}

fn hold_lane_and_feed<'a>(
    vk: &backend::VkBackend,
    lane: &'a LaneState,
) -> Result<(LaneHold<'a>, Vec<(VkSemaphore, u64)>), VkResult> {
    if let Some(&res) = vk.clocks.prologue_failure.get() {
        return Err(res);
    }
    hold_lane_for_feed(
        lane,
        true,
        None,
        &|| vk.ctx.card_waits(),
        &Vec::new,
        &|sem, val| vk.ctx.wait_card(sem, val),
    )
}

/// Flush only for uncovered title reads. Every submission waits for standing binds and copies.
fn hold_title_lane<'a>(
    vk: &backend::VkBackend,
    lane: &'a LaneState,
    reads_title: bool,
    feed: Option<QueuedFeed>,
) -> Result<(LaneHold<'a>, Vec<(VkSemaphore, u64)>), VkResult> {
    #[cfg(test)]
    if let Some(res) = FAIL_TITLE_HOLD.with(std::cell::Cell::take) {
        return Err(res);
    }
    if let Some(&res) = vk.clocks.prologue_failure.get() {
        return Err(res);
    }
    hold_lane_for_feed(
        lane,
        reads_title,
        feed.and_then(|batch| Some((batch, &vk.ctx.title_provider().ok()?.arena()?.feed))),
        &|| vk.ctx.card_waits(),
        &|| vk.ctx.standing_waits(),
        &|sem, val| vk.ctx.wait_card(sem, val),
    )
}

#[cfg(test)]
thread_local! {
    static FAIL_TITLE_HOLD: std::cell::Cell<Option<VkResult>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn lane_points() -> Result<Vec<(VkSemaphore, u64)>, VkResult> {
    Ok(last_points(active_lanes(), |lane| LAST[lane].load(Ordering::Acquire)))
}

/// Each lane's last point, a submit under way included: one that has claimed its point and not
/// yet returned from `vkQueueSubmit2` signals it too.
pub(crate) fn active_points() -> Result<Vec<(VkSemaphore, u64)>, VkResult> {
    let lanes = active_lanes();
    let claimed = active_lane_points(lanes);
    Ok(last_points(lanes, |lane| claimed[lane]))
}

fn last_points(lanes: &[LaneState], last: impl Fn(usize) -> u64) -> Vec<(VkSemaphore, u64)> {
    let points = lanes.iter().enumerate();
    let points = points.map(|(k, lane)| (lane.sem, last(k)));
    points.filter(|&(_, last)| last != 0).collect()
}

pub(crate) fn retire_since<T: Send + 'static>(thing: T, born: u64) {
    RETIRING.fetch_add(1, Ordering::Relaxed);
    let max_turn = OPENED.load(Ordering::Acquire);
    let was_empty = {
        let mut pending = PENDING_SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = pending.is_empty();
        pending.push(PendingSince {
            born,
            max_turn,
            thing: Box::new(RetireGuard(thing)),
        });
        PENDING_SINCE_COUNT.store(pending.len(), Ordering::SeqCst);
        was_empty
    };
    if was_empty {
        wake_reaper();
    }
}

pub(crate) fn retiring() -> u64 {
    RETIRING.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn retire_passed<T: 'static>(cmds: &[VkCommandBuffer], ours: impl Fn(&T) -> bool) {
    let watermark = OPENED.load(Ordering::Acquire);
    let mut entries: Vec<(u64, u64)> = cmds
        .iter()
        .filter_map(|&c| {
            list_shard(c)
                .get(&c)
                .filter(|l| l.turn != 0)
                .map(|l| (l.list_start, l.closed))
        })
        .collect();
    OpenSnapshot::build(&mut entries);
    let snapshot = OpenSnapshot { watermark, entries };
    let picked = |thing: &(dyn Any + Send)| thing.downcast_ref::<RetireGuard<T>>().is_some_and(|g| ours(&g.0));
    let mut gone: Vec<Box<dyn Any + Send>> = Vec::new();
    {
        let mut pending = PENDING_SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < pending.len() {
            if picked(&*pending[i].thing) && snapshot.is_clear(pending[i].born, pending[i].max_turn) {
                gone.push(pending.swap_remove(i).thing);
            } else {
                i += 1;
            }
        }
        PENDING_SINCE_COUNT.store(pending.len(), Ordering::SeqCst);
    }
    {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < retired.len() {
            if picked(&*retired[i]._thing) {
                gone.push(retired.swap_remove(i)._thing);
            } else {
                i += 1;
            }
        }
        RETIRED_COUNT.store(retired.len(), Ordering::SeqCst);
    }
    drop(gone);
}

impl Drop for Batch {
    fn drop(&mut self) {
        if self.recordings.is_empty() {
            return;
        }
        #[cfg(test)]
        before_end();
        let mut second = Vec::new();
        let mut readbacks = Vec::new();
        let mut ended_lists = Vec::new();
        let mut recent_updates: SmallVec<[(u64, usize, u64); 4]> = SmallVec::new();
        for (&cmd, &(id, closed)) in self.cmds.iter().zip(&self.recordings) {
            {
                let mut shard = list_shard(cmd);
                let Some(list) = shard.get_mut(&cmd).filter(|l| l.id == id) else {
                    continue;
                };
                list.pending -= 1;
                if let Some((lane, value)) = self.sent {
                    if let Some(before) = list.submitted(lane, value) {
                        second.push((cmd, before));
                    }
                    recent_updates.push((closed, lane, value));
                }
                if !list.queued() && let Some(discarded) = list.gone {
                    let (rb, removed) = remove_cmd(&mut shard, cmd, discarded);
                    readbacks.push(rb);
                    if let Some(removed) = removed {
                        ended_lists.push(removed);
                    }
                }
            }
            #[cfg(test)]
            between_shards();
        }
        if !recent_updates.is_empty() {
            let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
            for (closed, lane, value) in recent_updates {
                recent.submitted(closed, lane, value);
            }
        }
        if !readbacks.is_empty() || !ended_lists.is_empty() {
            let_go_many(readbacks, ended_lists);
        }
        if second.is_empty() || two_lanes_told() {
            return;
        }
        let (Some(point), Some(vk)) = (self.sent, backend::initialized()) else {
            return;
        };
        for (cmd, before) in second.into_iter().take_while(|_| !two_lanes_told()) {
            let reached = |l: usize| vk.clocks.lanes.get(l).map_or(u64::MAX, |c| vk.semaphore_value(c.sem));
            two_lanes(cmd, point, &before, || unfinished_elsewhere(&before, point.0, reached));
        }
    }
}

#[cfg(test)]
impl Batch {
    pub(super) fn submitted(mut self, lane: usize, point: (VkSemaphore, u64)) {
        self.sent = Some((lane, point.1));
        super::readback::on_submitted(&self.cmds, point);
    }
}

fn completed_lanes(clocks: &Clocks) -> [u64; LANES] {
    let Some(vk) = backend::get() else {
        return [u64::MAX; LANES];
    };
    std::array::from_fn(|k| {
        clocks.lanes.get(k).map_or(u64::MAX, |lane| {
            lane.through(vk, LAST[k].load(Ordering::Acquire))
        })
    })
}

fn extract_completed(retired: &mut Vec<Retired>, done: &[u64; LANES], dead: &mut Vec<Retired>) {
    let mut i = 0;
    while i < retired.len() {
        if retired[i].points.iter().zip(done).all(|(&p, &d)| p <= d) {
            dead.push(retired.swap_remove(i));
        } else {
            i += 1;
        }
    }
}

fn promote_pending_since_with(
    pending: &mut Vec<PendingSince>,
    snapshot: &OpenSnapshot,
    now_points: [u64; LANES],
    promoted: &mut Vec<Retired>,
) {
    let mut i = 0;
    while i < pending.len() {
        if snapshot.is_clear(pending[i].born, pending[i].max_turn) {
            let item = pending.swap_remove(i);
            promoted.push(Retired {
                points: now_points,
                _thing: item.thing,
            });
        } else {
            i += 1;
        }
    }
}

fn snapshot_open(scratch: &mut Vec<(u64, u64)>) -> OpenSnapshot {
    scratch.clear();
    // Lock all shards in ascending index order (matching `recycle`) so a continuation opened
    // on a lower shard with an inherited `list_start` cannot slip past while its predecessor
    // on a higher shard is concurrently removed.
    let guards: [jaxe_probe::MutexGuard<'static, Lists>; LIST_SHARDS] =
        std::array::from_fn(|i| {
            #[cfg(test)]
            before_snapshot_shard(i);
            LISTS[i].0.lock().unwrap_or_else(|e| e.into_inner())
        });
    let watermark = OPENED.load(Ordering::Acquire);
    for lists in &guards {
        scratch.extend(lists.values().filter(|l| l.turn != 0).map(|l| (l.list_start, l.closed)));
    }
    drop(guards);
    OpenSnapshot::build(scratch);
    OpenSnapshot {
        watermark,
        entries: std::mem::take(scratch),
    }
}

fn sweep_pending_since(clocks: &Clocks, open_scratch: &mut Vec<(u64, u64)>, promoted: &mut Vec<Retired>) {
    if PENDING_SINCE_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let snapshot = snapshot_open(open_scratch);
    promote_clear(&PENDING_SINCE, &PENDING_SINCE_COUNT, &snapshot, &clocks.lanes, promoted);
    *open_scratch = snapshot.entries;
    if !promoted.is_empty() {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        retired.append(promoted);
        RETIRED_COUNT.store(retired.len(), Ordering::Release);
    }
}

fn promote_clear(
    pending: &Mutex<Vec<PendingSince>>,
    count: &AtomicUsize,
    snapshot: &OpenSnapshot,
    lanes: &[LaneState],
    promoted: &mut Vec<Retired>,
) {
    promoted.clear();
    {
        let mut pending = pending.lock().unwrap_or_else(|e| e.into_inner());
        promote_pending_since_with(&mut pending, snapshot, [0; LANES], promoted);
        count.store(pending.len(), Ordering::Release);
    }
    if promoted.is_empty() {
        return;
    }
    let points = active_lane_points(lanes);
    for item in promoted.iter_mut() {
        item.points = points;
    }
}

fn collect_into(clocks: &Clocks, dead: &mut Vec<Retired>) {
    if RETIRED_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let done = completed_lanes(clocks);
    dead.clear();
    {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        if retired.is_empty() {
            RETIRED_COUNT.store(0, Ordering::Release);
            return;
        }
        extract_completed(&mut retired, &done, dead);
        RETIRED_COUNT.store(retired.len(), Ordering::Release);
    }
    dead.clear();
}

struct Reaper {
    parked: AtomicBool,
    lock: Mutex<bool>,
    wake: Condvar,
}

static REAPER: OnceLock<Option<Reaper>> = OnceLock::new();

fn reaper() -> Option<&'static Reaper> {
    clocks()?;
    REAPER
        .get_or_init(|| {
            match crate::host_thread::spawn(jaxe_linux::thread::Class::Io, "jaxe-retire", reaper_loop) {
                Ok(_) => Some(Reaper {
                    parked: AtomicBool::new(false),
                    lock: Mutex::new(true),
                    wake: Condvar::new(),
                }),
                Err(error) => {
                    tracing::error!(%error, "could not start the retirement reaper");
                    None
                }
            }
        })
        .as_ref()
}

fn wake_reaper() {
    let Some(r) = reaper() else {
        return;
    };
    if r.parked.load(Ordering::SeqCst) {
        let mut active = r.lock.lock().unwrap_or_else(|e| e.into_inner());
        *active = true;
        r.wake.notify_one();
    }
}

const REAPER_POLL: std::time::Duration = std::time::Duration::from_millis(2);

fn reaper_loop() {
    crate::topology::pin_background_worker();
    let (Some(clocks), Some(r)) = (clocks(), reaper()) else {
        return;
    };
    let mut open_scratch = Vec::new();
    let mut promoted = Vec::new();
    let mut dead = Vec::new();
    loop {
        sweep_pending_since(clocks, &mut open_scratch, &mut promoted);
        collect_into(clocks, &mut dead);
        super::readback::drain_completed();
        if PENDING_SINCE_COUNT.load(Ordering::Acquire) == 0
            && RETIRED_COUNT.load(Ordering::Acquire) == 0
            && !super::readback::needs_reaper()
        {
            let mut active = r.lock.lock().unwrap_or_else(|e| e.into_inner());
            r.parked.store(true, Ordering::SeqCst);
            while PENDING_SINCE_COUNT.load(Ordering::SeqCst) == 0
                && RETIRED_COUNT.load(Ordering::SeqCst) == 0
                && !super::readback::needs_reaper()
            {
                *active = false;
                active = r.wake.wait(active).unwrap_or_else(|e| e.into_inner());
            }
            r.parked.store(false, Ordering::Release);
        } else {
            std::thread::sleep(REAPER_POLL);
        }
    }
}

fn image_barriers(inits: &[ImageInit]) -> Vec<VkImageMemoryBarrier2> {
    inits
        .iter()
        .map(|i| VkImageMemoryBarrier2::transition(
            i.image.image,
            VkImageSubresourceRange::whole(i.image.format_info.aspect_mask(), i.image.desc.mip_levels.max(1), i.layers()),
            (i.image.desc.initial_layout(i.image.linear) as u32, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, 0),
            (VK_IMAGE_LAYOUT_GENERAL, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT),
        ))
        .collect()
}

pub(crate) fn last_point(lane: usize) -> Option<(VkSemaphore, u64)> {
    let clocks = clocks()?;
    let l = clocks.lanes.get(lane)?;
    let last = LAST[lane].load(Ordering::Acquire);
    (last != 0).then_some((l.sem, last))
}

pub(crate) fn assign(kind: QueueKind) -> usize {
    let Some(vk) = backend::get() else { return GRAPHICS };
    let mut queues = vk.clocks.queues.lock().unwrap_or_else(|e| e.into_inner());
    let lane = pick_lane(kind, &queues[..vk.clocks.lanes.len()], |l| vk.lane_is_dma(l), vk.kept_lane());
    queues[lane] += 1;
    lane
}

fn pick_lane(kind: QueueKind, assigned: &[u32], is_dma: impl Fn(usize) -> bool, urgent: Option<usize>) -> usize {
    let least = |dma: bool| {
        (1..assigned.len())
            .filter(|&l| Some(l) != urgent && is_dma(l) == dma)
            .min_by_key(|&l| assigned[l])
    };
    match kind {
        QueueKind::Graphics => GRAPHICS,
        QueueKind::Compute => least(false).unwrap_or(GRAPHICS),
        QueueKind::Transfer => least(true).or_else(|| least(false)).unwrap_or(GRAPHICS),
    }
}

pub(crate) fn unassign(lane: usize) {
    if let Some(clocks) = clocks() {
        let mut queues = clocks.queues.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = queues.get_mut(lane) {
            *n = n.saturating_sub(1);
        }
    }
}

pub(crate) use crate::console_side::Shift;

struct Mover {
    lane: usize,
    cmd: VkCommandBuffer,
    sem: VkSemaphore,
}

static MOVER: OnceLock<Option<Mover>> = OnceLock::new();
static MOVES: AtomicU64 = AtomicU64::new(0);

fn mover() -> Option<&'static Mover> {
    MOVER
        .get_or_init(|| {
            let vk = backend::get()?;
            let lane = mover_lane(vk.lanes().clamp(1, LANES), vk.kept_lane());
            let pool = vk.create_family_pool(vk.lane_family(lane))?;
            let cmd = vk.allocate_command_buffer(pool, false)?;
            let sem = vk.ctx.create_timeline_semaphore(0).ok()?;
            (vk.begin_command_buffer(cmd) && vk.end_command_buffer(cmd)).then_some(Mover { lane, cmd, sem })
        })
        .as_ref()
}

fn mover_lane(lanes: usize, urgent: Option<usize>) -> usize {
    (1..lanes).rev().find(|&l| Some(l) != urgent).unwrap_or(GRAPHICS)
}

fn nanos(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

pub(crate) fn quiet(timeout: std::time::Duration) -> bool {
    let (Some(vk), Some(clocks)) = (backend::get(), clocks()) else {
        return true;
    };
    let points: Vec<(VkSemaphore, u64)> = clocks
        .lanes
        .iter()
        .enumerate()
        .filter_map(|(k, l)| {
            let v = LAST[k].load(Ordering::Acquire);
            (v != 0).then_some((l.sem, v))
        })
        .collect();
    vk.wait_semaphores(&points, false, nanos(timeout))
}

pub(crate) fn shift(force: bool, place: impl FnOnce() -> bool, timeout: std::time::Duration) -> Shift {
    let (Some(vk), Some(mover)) = (backend::get(), mover()) else {
        return Shift::Unmoved;
    };
    let value = {
        let _mover_guard = MOVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let last = MOVES.load(Ordering::Acquire);
        if last != 0 && vk.semaphore_value(mover.sem) < last {
            return Shift::Pending;
        }
        let clocks = &vk.clocks;
        if !force {
            let done = completed_lanes(clocks);
            if (0..clocks.lanes.len()).any(|k| done[k] < LAST[k].load(Ordering::Acquire)) {
                return Shift::Busy;
            }
        }
        if !place() {
            return Shift::Unmoved;
        }
        let value = last + 1;
        let ready = if vk.ctx.title_provider().ok().and_then(crate::vk::provider::Provider::arena).is_some() {
            hold_lane_and_feed(vk, &clocks.lanes[mover.lane]).map(|(guard, waits)| (Some(guard), waits))
        } else {
            Ok((None, Vec::new()))
        };
        let sent = match ready {
            Ok((_lane, card_waits)) => {
                let _named = super::sends::naming(super::sends::Kind::Mover);
                vk.queue_submit2_with_card(mover.lane, &[mover.cmd], &[], &[(mover.sem, value)], &card_waits)
            }
            Err(res) => Err(res),
        };
        if let Err(res) = sent {
            tracing::warn!(res, "title memory moves not started off the title's submissions");
            return Shift::Moved;
        }
        MOVES.store(value, Ordering::Release);
        value
    };
    vk.wait_semaphores(&[(mover.sem, value)], false, nanos(timeout));
    Shift::Moved
}

pub(crate) fn memory_barrier(cmd: VkCommandBuffer) {
    let Some(vk) = backend::get() else {
        return;
    };
    vk.ctx.memory_barrier(cmd);
}

fn work_lane(clocks: &Clocks, done: &[u64; LANES], from: usize) -> usize {
    let vk = backend::get();
    choose_work_lane(
        clocks.lanes.len(),
        done,
        |l| LAST[l].load(Ordering::Acquire),
        |l| vk.is_some_and(|vk| vk.lane_is_dma(l)),
        vk.and_then(|vk| vk.kept_lane()),
        from,
        !super::queue::card_waits_running(),
    )
}

fn choose_work_lane(
    lanes: usize,
    done: &[u64; LANES],
    last_of: impl Fn(usize) -> u64,
    dma: impl Fn(usize) -> bool,
    urgent: Option<usize>,
    from: usize,
    prefer_compute: bool,
) -> usize {
    let usable = |l: usize| !dma(l) && Some(l) != urgent;
    let least_busy_compute = || {
        (1..lanes)
            .filter(|&l| usable(l))
            .min_by_key(|&l| last_of(l).saturating_sub(done[l]))
    };
    // A graphics prologue behind a long draw also holds up the other lanes waiting for it.
    // Let it overlap the draw. A title memory wait can need later work to release
    // it, so work_lane disables this choice while such a wait is outstanding.
    if prefer_compute && from == GRAPHICS {
        return least_busy_compute().unwrap_or(GRAPHICS);
    }
    (1..lanes)
        .chain([GRAPHICS])
        .filter(|&l| usable(l))
        .find(|&l| done[l] >= last_of(l))
        .or_else(|| usable(from).then_some(from))
        .or_else(least_busy_compute)
        .unwrap_or(GRAPHICS)
}

fn collect_images(mut earlier: Vec<RetileJob>) -> (ImageWork, u64) {
    let (stolen, batch) = URGENT_QUEUE.steal();
    for item in &stolen {
        item.job.image.set_urgent_init_pending(false);
    }
    let (mut pending, mut work) = URGENT_QUEUE.collect(batch, crate::d3d12x::textures::take_pending, take_images);
    let sort = !earlier.is_empty() || !stolen.is_empty() || !work.retiles.is_empty();
    pending.append(&mut work.retiles);
    if earlier.is_empty() {
        std::mem::swap(&mut earlier, &mut pending);
    }
    work.retiles = earlier;
    for item in stolen {
        work.urgent(item.job);
    }
    work.retiles.append(&mut pending);
    if sort {
        crate::d3d12x::textures::sort_retile_jobs(&mut work.retiles);
    }
    (work, batch)
}

fn pending_commits(batch: u64) -> bool {
    let waiting = URGENT_QUEUE.has_in_flight(batch);
    if crate::d3d12x::bindless_split::any_dirty() {
        return true;
    }
    if waiting {
        URGENT_QUEUE.wait_batch_submitted(batch);
    }
    crate::d3d12x::textures::promotions_pending() || (waiting && crate::d3d12x::bindless_split::any_dirty())
}

struct RecordedPrologue {
    descriptors_only: bool,
    required: bool,
    /// It begins with a barrier behind the prologue before it, which ran on the same lane.
    follows: bool,
    cmd: VkCommandBuffer,
    inits: Vec<ImageInit>,
    used: crate::d3d12x::textures::RetileHold,
    compacts: Vec<crate::d3d12x::textures::CompactDone>,
    commits: Option<crate::d3d12x::bindless_split::RingLease>,
    /// The NV05 pager's staged title writes copied into its card memory (`pager_vram`).
    vram: Option<crate::pager_vram::Upload>,
    streamed: Option<crate::d3d12x::host_textures::send::Recorded<'static>>,
}

fn record_prologue_body(
    vk: &backend::VkBackend,
    cmd: VkCommandBuffer,
    ImageWork { mut inits, retiles }: ImageWork,
    mut compacts: Vec<crate::d3d12x::textures::CompactDone>,
    tail: Tail,
) -> Result<RecordedPrologue, (VkResult, Vec<ImageInit>)> {
    let streamed = !matches!(tail, Tail::Urgent(_));
    // Placed chunks' copies first: the retiles below may read a chunk placed since the last
    // prologue, from card memory. The upload ends with a barrier.
    let vram = match tail {
        Tail::Prologue(_) | Tail::AfterDma(_) => crate::pager_vram::record(vk, cmd),
        Tail::Streamed | Tail::Urgent(_) => None,
    };
    if !inits.is_empty() {
        crate::vk::retile::cmd_image_barriers(vk.ctx, cmd, &image_barriers(&inits));
        record_zeros(vk, cmd, &inits);
    }
    let streamed = if streamed && crate::d3d12x::streamed::queued() {
        vk.ctx.retiler().ok().map(|retiler| crate::d3d12x::streamed::record(retiler, cmd))
    } else {
        None
    };
    let mut required = !inits.is_empty() || !retiles.is_empty() || !compacts.is_empty() || vram.is_some();
    let mut used = crate::d3d12x::textures::RetileHold::with_capacity(retiles.len());
    if !retiles.is_empty() {
        memory_barrier(cmd);
        used.record(cmd, retiles);
    }
    if !compacts.is_empty() {
        memory_barrier(cmd);
        crate::d3d12x::textures::record_compactions(cmd, &mut compacts);
    }
    memory_barrier(cmd);
    let mut commits = None;
    match tail {
        Tail::Prologue(batch) | Tail::AfterDma(batch) => {
            commits = crate::d3d12x::bindless_split::record_prologue_commits_synced(vk, cmd);
            let mut late = ImageWork::default();
            for job in URGENT_QUEUE.sync_before_submit(batch, commits.is_some()) {
                late.urgent(job);
            }
            if !late.inits.is_empty() {
                crate::vk::retile::cmd_image_barriers(vk.ctx, cmd, &image_barriers(&late.inits));
                clear_urgent_init_pending(&late.inits);
                inits.append(&mut late.inits);
                crate::d3d12x::textures::sort_retile_jobs(&mut late.retiles);
                required = true;
                memory_barrier(cmd);
                used.record(cmd, late.retiles);
                memory_barrier(cmd);
            }
            let promoted = crate::d3d12x::textures::take_promoted();
            if !promoted.is_empty() {
                required = true;
                memory_barrier(cmd);
                used.record(cmd, promoted);
                memory_barrier(cmd);
            }
        }
        Tail::Streamed => {}
        Tail::Urgent(copies) => {
            if !copies.is_empty() {
                record_slot_copies(cmd, &copies);
                URGENT_COPIES.fetch_add(copies.len() as u64, Ordering::Relaxed);
            }
        }
    }
    if let Err(res) = vk.try_end_command_buffer(cmd) {
        return Err((res, inits));
    }
    Ok(RecordedPrologue {
        descriptors_only: !required && streamed.is_none() && commits.is_some(),
        required: required || commits.is_some(),
        follows: false,
        cmd,
        inits,
        used,
        compacts,
        commits,
        vram,
        streamed,
    })
}

fn publish_failure(
    failure: &OnceLock<VkResult>,
    res: VkResult,
    clear_inits: impl FnOnce(),
    release: impl FnOnce(),
) {
    // A submitter that stole before this batch was popped can drain dirty
    // retiles as soon as the pending flags clear, without waiting for the batch.
    let _ = failure.set(res);
    clear_inits();
    release();
}

#[cold]
fn prologue_failure(
    clocks: &Clocks,
    res: VkResult,
    inits: &[ImageInit],
    release: impl FnOnce(),
) -> VkResult {
    publish_failure(&clocks.prologue_failure, res, || clear_urgent_init_pending(inits), release);
    tracing::error!(res, "could not send the commands required before submission");
    super::report_failure("Failed to send a command prologue", res == crate::vk::ffi::VK_ERROR_DEVICE_LOST);
    res
}

fn record_prologue_cmd(
    vk: &backend::VkBackend,
    mut p: PrologueGuard,
    lane: usize,
    done_lane: u64,
    work: ImageWork,
    compacts: Vec<crate::d3d12x::textures::CompactDone>,
    tail: Tail,
    #[cfg(feature = "frame-work")] mark: Option<crate::frame::PresentMark>,
) -> Result<Inline<RecordedPrologue, PrologueGuard>, VkResult> {
    let cmd = match p.lanes[lane].begin(vk, lane, done_lane) {
        Ok(cmd) => cmd,
        Err(res) => {
            // Unrecorded work can still be returned under the prologue lock,
            // except after DMA, where the retry would lose its semaphore wait.
            if res != crate::vk::ffi::VK_ERROR_DEVICE_LOST && !matches!(tail, Tail::AfterDma(_)) {
                work.put_back();
                return Err(res);
            }
            return Err(prologue_failure(&vk.clocks, res, &work.inits, || drop(p)));
        }
    };
    let streamed_only = matches!(tail, Tail::Streamed);
    let follows = !vk.lane_is_dma(lane) && vk.clocks.lanes[lane].ran_prologue(p.last);
    if follows {
        memory_barrier(cmd);
    }
    let record = || record_prologue_body(vk, cmd, work, compacts, tail).map(|rec| RecordedPrologue { follows, ..rec });
    #[cfg(feature = "frame-work")]
    let record = || super::work::prologue(mark, lane, cmd, record);
    match record() {
        Ok(rec) => Ok(Inline { rec, p }),
        Err((res, inits)) => {
            p.lanes[lane].spare.push((cmd, 0));
            if streamed_only && inits.is_empty() && res != crate::vk::ffi::VK_ERROR_DEVICE_LOST {
                return Err(res);
            }
            Err(prologue_failure(&vk.clocks, res, &inits, || drop(p)))
        }
    }
}

fn submit_standalone_prologue(
    clocks: &Clocks,
    vk: &backend::VkBackend,
    lane: usize,
    work: Inline<RecordedPrologue, PrologueGuard>,
    after: Option<(VkSemaphore, u64)>,
    mark: Option<crate::frame::PresentMark>,
) -> Result<Streamed, VkResult> {
    let prev = work.p.last;
    let point = prev + 1;
    let mut waits: Vec<(VkSemaphore, u64)> = Vec::new();
    if !work.rec.follows && prologue_pending(vk, clocks.prologue_sem, prev) {
        waits.push((clocks.prologue_sem, prev));
    }
    if let Some(after) = after {
        waits.push(after);
    }
    waits.extend(urgent_pending(clocks, vk));
    let (mut lane_last, card_waits) = match hold_lane_and_feed(vk, &clocks.lanes[lane]) {
        Ok(ready) => ready,
        Err(res) => return Err(work.unsent(clocks, lane, res)),
    };
    let value = *lane_last + 1;
    clocks.lanes[lane].claimed.store(value, Ordering::Release);
    let signals = [(clocks.lanes[lane].sem, value), (clocks.prologue_sem, point)];
    let sent = {
        let _named = super::sends::naming(super::sends::Kind::Prologue);
        vk.queue_submit_batches(lane, &[work.rec.cmd], &waits, &signals, &card_waits, false, false, mark)
    };
    if let Err(res) = sent {
        clocks.lanes[lane].claimed.store(*lane_last, Ordering::Release);
        drop(lane_last);
        return Err(work.unsent(clocks, lane, res));
    }
    let Inline { mut p, mut rec } = work;
    *lane_last = value;
    LAST[lane].store(value, Ordering::Release);
    p.last = point;
    PROLOGUE_LAST.store(point, Ordering::Release);
    clocks.lanes[lane].own_prologue.store(point, Ordering::Release);
    p.lanes[lane].spare.push((rec.cmd, value));
    drop(lane_last);
    clear_urgent_init_pending(&rec.inits);
    for c in &mut rec.compacts {
        c.mark_submitted();
    }
    let recorded = rec.streamed.take();
    retire_submitted((rec.inits, rec.used, rec.compacts, rec.commits, rec.vram));
    Ok(Streamed { recorded, lane, value })
}

/// An inline prologue: the fields drop in order, so `rec` goes first while `clocks.prologue` is still held and its streamed ops requeue under the lock.
struct Inline<R, G> {
    rec: R,
    p: G,
}

impl Inline<RecordedPrologue, PrologueGuard> {
    #[cold]
    fn unsent(self, clocks: &Clocks, lane: usize, res: VkResult) -> VkResult {
        let Self { mut p, mut rec } = self;
        p.lanes[lane].spare.push((rec.cmd, 0));
        drop(rec.streamed.take());
        let release = || {
            clear_urgent_init_pending(&rec.inits);
            drop(p);
            retire_submitted((rec.inits, rec.used, rec.compacts, rec.commits, rec.vram));
        };
        if rec.required || res == crate::vk::ffi::VK_ERROR_DEVICE_LOST {
            prologue_failure(clocks, res, &[], release)
        } else {
            release();
            res
        }
    }
}

#[must_use = "a prologue's streamed ops are given to streamed_submitted once clocks.prologue is let go"]
struct Streamed {
    recorded: Option<crate::d3d12x::host_textures::send::Recorded<'static>>,
    lane: usize,
    value: u64,
}

fn streamed_submitted(streamed: Streamed) {
    if let Some(recorded) = streamed.recorded {
        let (sent, shows) = crate::d3d12x::streamed::submitted(recorded);
        retire_submitted(sent);
        if shows.is_empty() {
            return;
        }
        let mut before: [u64; LANES] = std::array::from_fn(|k| LAST[k].load(Ordering::Acquire));
        let (first, rest) = crate::d3d12x::streamed::first_shows(shows);
        if !first.is_empty() {
            // A handle that shows no texture yet is shown now, not when the submission retires:
            // the title is told a read landed before this and draws with the new handle at once,
            // so a show held to the retire left those frames reading the zero placeholder (#1561:
            // the flicker with streaming on). The prologue's uploads end in an all-commands
            // barrier, and every later title submission waits on the prologue, so what the title
            // sends from now on reads the texels. Lists already sent, on the prologue's own lane
            // too, count as pending; the title does not sample a handle it was not yet told of.
            let mut now = before;
            now[streamed.lane] = streamed.value.saturating_sub(1);
            let done = clocks().map_or([u64::MAX; LANES], completed_lanes);
            crate::d3d12x::streamed::make_shows(first, pending_before(&now, &done));
        }
        if !rest.is_empty() {
            // A handle that shows a texture already is sampled by lists on the card: it moves to
            // the new one only once the upload into it has retired.
            before[streamed.lane] = 0;
            retire_at(streamed.lane, streamed.value, ShowsAtPoint { shows: Some(rest), before });
        }
    }
}

struct ShowsAtPoint {
    shows: Option<crate::d3d12x::host_textures::send::Shows>,
    before: [u64; LANES],
}

impl Drop for ShowsAtPoint {
    fn drop(&mut self) {
        if let Some(shows) = self.shows.take() {
            let done = clocks().map_or([u64::MAX; LANES], completed_lanes);
            crate::d3d12x::streamed::make_shows(shows, pending_before(&self.before, &done));
        }
    }
}

pub(super) fn retire_at<T: Send + 'static>(lane: usize, value: u64, thing: T) {
    let mut points = [0; LANES];
    points[lane] = value;
    push_retired(Retired {
        points,
        _thing: Box::new(thing),
    });
}

fn pending_before(before: &[u64; LANES], done: &[u64; LANES]) -> bool {
    before.iter().zip(done).any(|(&b, &d)| b > d)
}

pub(crate) fn send_streamed_now() -> Result<(), VkResult> {
    let (Some(vk), Some(clocks)) = (backend::get(), clocks()) else {
        return Ok(());
    };
    let p = clocks.lock_prologue();
    if !crate::d3d12x::streamed::queued() {
        return Ok(());
    }
    let done = completed_lanes(clocks);
    let lane = work_lane(clocks, &done, GRAPHICS);
    let work = record_prologue_cmd(vk, p, lane, done[lane], ImageWork::default(), Vec::new(), Tail::Streamed, #[cfg(feature = "frame-work")] None)?;
    let streamed = submit_standalone_prologue(clocks, vk, lane, work, None, None)?;
    streamed_submitted(streamed);
    Ok(())
}

fn flush_after_dma(clocks: &'static Clocks, vk: &backend::VkBackend, from: usize, retiles: Vec<RetileJob>, after: (VkSemaphore, u64)) -> Result<(), VkResult> {
    for r in &retiles {
        crate::d3d12x::textures::prepare_retile_job(r);
    }
    crate::d3d12x::textures::prepare_pending_unlocked();
    crate::d3d12x::bindless_split::sync_table_writes();
    let p = clocks.lock_prologue();
    crate::d3d12x::bindless_split::sync_table_writes();
    let (work, popped_batch) = collect_images(retiles);
    if work.is_empty() && !pending_commits(popped_batch) {
        return clocks.prologue_failure.get().copied().map_or(Ok(()), Err);
    }
    let done = completed_lanes(clocks);
    let lane = if work.needs_graphics() {
        GRAPHICS
    } else {
        work_lane(clocks, &done, from)
    };
    let work = record_prologue_cmd(vk, p, lane, done[lane], work, Vec::new(), Tail::AfterDma(popped_batch), #[cfg(feature = "frame-work")] None)?;
    let streamed = submit_standalone_prologue(clocks, vk, lane, work, Some(after), None)?;
    streamed_submitted(streamed);
    Ok(())
}

// Lock order, prologue path: `clocks.prologue` -> `URGENT_QUEUE.state` (leaf) / texture store / `ENGINE` (leaf) -> `clocks.lanes[lane].lock` -> `VkQueueHandle::lock`.
// Urgent worker: `URGENT_QUEUE.state`, then `ENGINE` (dropped before recording), then `clocks.urgent_pool` -> `clocks.lanes[urgent].lock` -> `VkQueueHandle::lock`.

#[derive(Clone, Copy, Debug)]
pub(crate) struct UrgentSlotCopy {
    pub src_buf: VkBuffer,
    pub src_off: u64,
    pub dst_buf: VkBuffer,
    pub dst_off: u64,
    pub bytes: u64,
}

enum Tail {
    Prologue(u64),
    AfterDma(u64),
    Streamed,
    Urgent(Vec<UrgentSlotCopy>),
}

const MAX_URGENT_BATCH: usize = 64;
const URGENT_BATCH_IMMEDIATE: usize = 16;
const URGENT_COALESCE_WINDOW: std::time::Duration = std::time::Duration::from_millis(1);

struct UrgentItem<J> {
    job: J,
    slot: Option<(u64, [u32; 8])>,
}

struct UrgentQueueState<J> {
    pending: std::collections::VecDeque<UrgentItem<J>>,
    popped_batch: u64,
    submitted_batch: u64,
    #[cfg(test)]
    parked: usize,
}

struct UrgentQueue<J> {
    state: Mutex<UrgentQueueState<J>>,
    work_cv: Condvar,
    done_cv: Condvar,
    submitted_fast: AtomicU64,
    #[cfg(test)]
    parked_cv: Condvar,
}

impl<J> UrgentQueue<J> {
    const fn new() -> Self {
        Self {
            state: Mutex::new(UrgentQueueState {
                pending: std::collections::VecDeque::new(),
                popped_batch: 0,
                submitted_batch: 0,
                #[cfg(test)]
                parked: 0,
            }),
            work_cv: Condvar::new(),
            done_cv: Condvar::new(),
            submitted_fast: AtomicU64::new(0),
            #[cfg(test)]
            parked_cv: Condvar::new(),
        }
    }

    #[cfg(test)]
    fn parking(&self, s: &mut UrgentQueueState<J>) {
        s.parked += 1;
        self.parked_cv.notify_all();
    }

    #[cfg(test)]
    fn unparked(&self, s: &mut UrgentQueueState<J>) {
        s.parked -= 1;
    }

    #[cfg(test)]
    fn await_parked(&self, at_least: usize) {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (_s, waited) = self
            .parked_cv
            .wait_timeout_while(s, std::time::Duration::from_secs(10), |s| s.parked < at_least)
            .unwrap_or_else(|e| e.into_inner());
        assert!(!waited.timed_out(), "{at_least} threads never parked on the urgent queue");
    }

    fn push(&self, item: UrgentItem<J>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.pending.push_back(item);
        let len = s.pending.len();
        drop(s);
        if len == 1 || len == URGENT_BATCH_IMMEDIATE {
            self.work_cv.notify_one();
        }
    }

    fn steal(&self) -> (Vec<UrgentItem<J>>, u64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let stolen = if s.pending.is_empty() {
            Vec::new()
        } else {
            s.pending.drain(..).collect()
        };
        (stolen, s.popped_batch)
    }

    fn collect<I>(
        &self,
        batch: u64,
        mut notices: impl FnMut() -> (Vec<J>, bool),
        images: impl FnOnce() -> I,
    ) -> (Vec<J>, I) {
        let in_flight = self.has_in_flight(batch);
        let (mut jobs, deferred) = notices();
        if deferred && in_flight {
            self.wait_batch_submitted(batch);
            jobs.extend(notices().0);
        }
        (jobs, images())
    }

    fn has_in_flight(&self, target_batch: u64) -> bool {
        target_batch != 0 && self.submitted_fast.load(Ordering::Acquire) < target_batch
    }

    fn wait_batch_submitted(&self, target_batch: u64) {
        if target_batch == 0 || self.submitted_fast.load(Ordering::Acquire) >= target_batch {
            return;
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while s.submitted_batch < target_batch {
            #[cfg(test)]
            self.parking(&mut s);
            s = self.done_cv.wait(s).unwrap_or_else(|e| e.into_inner());
            #[cfg(test)]
            self.unparked(&mut s);
        }
        drop(s);
    }

    fn sync_before_submit(&self, batch: u64, had_commits: bool) -> Vec<J> {
        if !had_commits {
            self.wait_batch_submitted(batch);
            return Vec::new();
        }
        let (pending, popped) = self.steal();
        self.wait_batch_submitted(popped.max(batch));
        pending.into_iter().map(|item| item.job).collect()
    }

    #[cfg(test)]
    fn pop_batch(
        &self,
        max_batch: usize,
        min_immediate: usize,
        coalesce_window: std::time::Duration,
    ) -> (Vec<UrgentItem<J>>, u64) {
        let (batch, id, ()) = self.claim_batch(max_batch, min_immediate, coalesce_window, || Some(()));
        (batch, id)
    }

    fn claim_batch<T>(
        &self,
        max_batch: usize,
        min_immediate: usize,
        coalesce_window: std::time::Duration,
        mut claim: impl FnMut() -> Option<T>,
    ) -> (Vec<UrgentItem<J>>, u64, T) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            while s.pending.is_empty() {
                s = self.work_cv.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if !coalesce_window.is_zero() && s.pending.len() < min_immediate {
                let deadline = std::time::Instant::now() + coalesce_window;
                while !s.pending.is_empty() && s.pending.len() < min_immediate {
                    let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) else {
                        break;
                    };
                    #[cfg(test)]
                    self.parking(&mut s);
                    let (guard, res) = self.work_cv.wait_timeout(s, rem).unwrap_or_else(|e| e.into_inner());
                    s = guard;
                    #[cfg(test)]
                    self.unparked(&mut s);
                    if res.timed_out() {
                        break;
                    }
                }
                if s.pending.is_empty() {
                    continue;
                }
            }
            // Acquire the frame-generation lending guard outside this leaf lock.
            // A prologue may have stolen everything while we were acquiring it.
            drop(s);
            let target = claim();
            s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.pending.is_empty() {
                continue;
            }
            let Some(target) = target else {
                // Leave each upload and its descriptor together for steal().
                // Once stolen, the next push wakes this worker again.
                #[cfg(test)]
                self.parking(&mut s);
                s = self.work_cv.wait(s).unwrap_or_else(|e| e.into_inner());
                #[cfg(test)]
                self.unparked(&mut s);
                continue;
            };
            let take = s.pending.len().min(max_batch.max(1));
            let batch: Vec<_> = s.pending.drain(..take).collect();
            s.popped_batch += 1;
            let batch_id = s.popped_batch;
            return (batch, batch_id, target);
        }
    }

    fn finish_batch(&self, batch_id: u64) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if batch_id > s.submitted_batch {
            s.submitted_batch = batch_id;
            self.submitted_fast.store(batch_id, Ordering::Release);
        }
        self.done_cv.notify_all();
    }
}

static URGENT_QUEUE: UrgentQueue<RetileJob> = UrgentQueue::new();
static URGENT_WORKER: OnceLock<()> = OnceLock::new();

static URGENT_LAST: AtomicU64 = AtomicU64::new(0);
static URGENT_SENT: AtomicU64 = AtomicU64::new(0);
static URGENT_COPIES: AtomicU64 = AtomicU64::new(0);
static URGENT_FALLBACKS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn urgent_stats() -> (u64, u64, u64) {
    (
        URGENT_SENT.load(Ordering::Relaxed),
        URGENT_COPIES.load(Ordering::Relaxed),
        URGENT_FALLBACKS.load(Ordering::Relaxed),
    )
}

fn note_urgent(counter: &AtomicU64, what: &'static str) {
    let n = counter.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        let (sent, copies, fallbacks) = urgent_stats();
        tracing::info!(what, sent, copies, fallbacks, "urgent lane: retiles sent on the kept compute queue");
    }
}

fn urgent_pending(clocks: &Clocks, vk: &backend::VkBackend) -> Option<(VkSemaphore, u64)> {
    let point = URGENT_LAST.load(Ordering::Acquire);
    if point == 0 {
        return None;
    }
    let lane = clocks.lanes.get(vk.kept_lane()?)?;
    (lane.through(vk, point) < point).then_some((lane.sem, point))
}

fn urgent_target() -> Option<(&'static Clocks, &'static backend::VkBackend, usize)> {
    let vk = backend::get()?;
    let clocks = clocks()?;
    let lane = vk.urgent_lane()?;
    (lane < clocks.lanes.len()).then_some((clocks, vk, lane))
}

pub(crate) fn has_urgent_lane() -> bool {
    urgent_target().is_some()
}

pub(crate) fn record_slot_copies(cmd: VkCommandBuffer, copies: &[UrgentSlotCopy]) {
    let Some(vk) = backend::get() else {
        return;
    };
    if copies.is_empty() {
        return;
    }
    for c in copies {
        let region = backend::VkBufferCopy { srcOffset: c.src_off, dstOffset: c.dst_off, size: c.bytes };
        unsafe { (vk.ctx.dev.cmd_copy_buffer)(cmd, c.src_buf, c.dst_buf, 1, &region) };
    }
    let mem = VkMemoryBarrier2::between(
        (backend::VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, backend::VK_ACCESS_2_TRANSFER_WRITE_BIT),
        (VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, backend::VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_MEMORY_READ_BIT),
    );
    unsafe { vk.ctx.barriers(cmd, &[mem], &[], &[]) };
}

impl Commands {
    fn begin(&mut self, vk: &backend::VkBackend, lane: usize, done: u64) -> Result<VkCommandBuffer, VkResult> {
        debug_assert!(!vk.lane_is_dma(lane), "a prologue on DMA lane {lane}");
        let cmd = self.take_command(
            done,
            || vk.try_create_family_pool(vk.lane_family(lane)),
            |pool| vk.try_allocate_command_buffer(pool, false),
            |cmd| vk.reset_command_buffer(cmd),
        )?;
        if let Err(res) = vk.try_begin_command_buffer_for(cmd, 0, || None) {
            vk.free_command_buffers(self.pool, &[cmd]);
            return Err(res);
        }
        Ok(cmd)
    }

    fn take_command(
        &mut self,
        done: u64,
        create: impl FnOnce() -> Result<VkCommandPool, VkResult>,
        allocate: impl FnOnce(VkCommandPool) -> Result<VkCommandBuffer, VkResult>,
        reset: impl FnOnce(VkCommandBuffer) -> Result<(), VkResult>,
    ) -> Result<VkCommandBuffer, VkResult> {
        if let Some(i) = self.spare.iter().position(|&(_, at)| at <= done) {
            reset(self.spare[i].0)?;
            return Ok(self.spare.swap_remove(i).0);
        }
        if self.pool == VK_NULL_HANDLE {
            self.pool = create()?;
        }
        allocate(self.pool)
    }
}

struct FinishBatchGuard(Option<u64>);

impl FinishBatchGuard {
    fn fail(&mut self, clocks: &Clocks, res: VkResult, inits: &[ImageInit]) {
        prologue_failure(clocks, res, inits, || self.finish());
    }

    fn finish(&mut self) {
        if let Some(batch_id) = self.0.take() {
            URGENT_QUEUE.finish_batch(batch_id);
        }
    }
}

impl Drop for FinishBatchGuard {
    fn drop(&mut self) {
        self.finish();
    }
}

fn submit_urgent_batch(
    clocks: &Clocks,
    vk: &backend::VkBackend,
    lane: usize,
    batch: Vec<UrgentItem<RetileJob>>,
    batch_id: u64,
) {
    let mut finish = FinishBatchGuard(Some(batch_id));
    let mut work = ImageWork { inits: Vec::with_capacity(batch.len()), retiles: Vec::with_capacity(batch.len()) };
    let mut slots = Vec::new();
    for item in batch {
        work.urgent(item.job);
        if let Some(slot) = item.slot {
            slots.push(slot);
        }
    }
    crate::d3d12x::textures::sort_retile_jobs(&mut work.retiles);

    let mut up = clocks.urgent_pool.lock().unwrap_or_else(|e| e.into_inner());
    let sem = clocks.lanes[lane].sem;
    let done = clocks.lanes[lane].through(vk, LAST[lane].load(Ordering::Acquire));
    let cmd = match up.begin(vk, lane, done) {
        Ok(cmd) => cmd,
        Err(res) => {
            drop(up);
            if !slots.is_empty() {
                let mut order = crate::d3d12x::bindless_split::lock_commit_order();
                for &(handle, _) in &slots {
                    order.urgent_failed(handle);
                }
            }
            // A waiting submitter can already have recorded the descriptor commit.
            // It cannot consume a retry posted to the next prologue.
            finish.fail(clocks, res, &work.inits);
            return;
        }
    };

    let mut copies = Vec::with_capacity(slots.len());
    let mut leases = Vec::with_capacity(slots.len());
    let mut staged_handles = Vec::with_capacity(slots.len());
    if !slots.is_empty() {
        let mut order = crate::d3d12x::bindless_split::lock_commit_order();
        for (handle, words) in slots {
            match order.stage_single_slot(handle, words) {
                Some(staged) => {
                    copies.push(staged.copy);
                    leases.push(staged.lease);
                    staged_handles.push(handle);
                }
                None => order.urgent_failed(handle),
            }
        }
        drop(order);
    }

    let rec = match record_prologue_body(vk, cmd, work, Vec::new(), Tail::Urgent(copies)) {
        Ok(rec) => rec,
        Err((res, inits)) => {
            up.spare.push((cmd, 0));
            drop(up);
            if !staged_handles.is_empty() {
                let mut order = crate::d3d12x::bindless_split::lock_commit_order();
                for handle in staged_handles {
                    order.urgent_failed(handle);
                }
            }
            finish.fail(clocks, res, &inits);
            return;
        }
    };

    let sent = match hold_lane_and_feed(vk, &clocks.lanes[lane]) {
        Ok((mut lane_last, card_waits)) => {
            let value = *lane_last + 1;
            clocks.lanes[lane].claimed.store(value, Ordering::Release);
            let _named = super::sends::naming(super::sends::Kind::Urgent);
            let sent = vk.queue_submit2_with_card(lane, &[rec.cmd], &[], &[(sem, value)], &card_waits);
            if sent.is_ok() {
                *lane_last = value;
                LAST[lane].store(value, Ordering::Release);
                URGENT_LAST.store(value, Ordering::Release);
                clear_urgent_init_pending(&rec.inits);
                up.spare.push((rec.cmd, value));
            } else {
                clocks.lanes[lane].claimed.store(*lane_last, Ordering::Release);
                up.spare.push((rec.cmd, 0));
            }
            drop(lane_last);
            sent
        }
        Err(res) => {
            up.spare.push((rec.cmd, 0));
            Err(res)
        }
    };
    drop(up);

    match sent {
        Ok(()) => {
            finish.finish();
            note_urgent(&URGENT_SENT, "sent");
            if !leases.is_empty() {
                retire_submitted(leases);
            }
        }
        Err(res) => {
            tracing::error!(res, lane, "vkQueueSubmit2 failed for an urgent retile batch");
            if !staged_handles.is_empty() {
                let mut order = crate::d3d12x::bindless_split::lock_commit_order();
                for handle in staged_handles {
                    order.urgent_failed(handle);
                }
            }
            note_urgent(&URGENT_FALLBACKS, "fallback");
            finish.fail(clocks, res, &rec.inits);
        }
    }
    retire_submitted((rec.inits, rec.used, rec.compacts, rec.commits, rec.vram));
}

fn urgent_worker_loop() {
    loop {
        let (batch, batch_id, (_lent, (clocks, vk, lane))) = URGENT_QUEUE.claim_batch(
            MAX_URGENT_BATCH,
            URGENT_BATCH_IMMEDIATE,
            URGENT_COALESCE_WINDOW,
            || {
                let lent = crate::vk::framegen::lending();
                Some((lent, urgent_target()?))
            },
        );
        submit_urgent_batch(clocks, vk, lane, batch, batch_id);
    }
}

fn ensure_urgent_worker() {
    URGENT_WORKER.get_or_init(|| {
        let _ = jaxe_linux::thread::spawn(jaxe_linux::thread::Class::Present, "urgent-retile", 0, urgent_worker_loop);
    });
}

pub(super) fn enqueue_urgent(job: RetileJob, slot: Option<(u64, [u32; 8])>) {
    crate::d3d12x::textures::prepare_retile_job(&job);
    ensure_urgent_worker();
    URGENT_QUEUE.push(UrgentItem { job, slot });
}

pub(super) struct SignalSegment<'a> {
    pub(super) cmd_end: usize,
    pub(super) signals: &'a [(VkSemaphore, u64)],
}

pub(crate) fn submit_tracked_signal(
    lane: usize,
    waits: &[(VkSemaphore, u64)],
    signal: (VkSemaphore, u64),
) -> Result<Option<(VkSemaphore, u64)>, VkResult> {
    let seg = [SignalSegment { cmd_end: 0, signals: std::slice::from_ref(&signal) }];
    submit_inner(lane, Batch::default(), waits, &seg, true, Vec::new(), false, None, false, None, None)
}

pub(super) fn submit_empty() -> Result<Option<(VkSemaphore, u64)>, VkResult> {
    let seg = [SignalSegment { cmd_end: 0, signals: &[] }];
    submit_inner(GRAPHICS, Batch::default(), &[], &seg, false, Vec::new(), false, None, false, None, None)
}

pub(super) fn lane_semaphore(lane: usize) -> Option<VkSemaphore> {
    let clocks = clocks()?;
    Some(clocks.lanes[lane.min(clocks.lanes.len() - 1)].sem)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn submit_retaining_fences(
    lane: usize,
    cmds: Batch,
    waits: &[(VkSemaphore, u64)],
    fences: Vec<super::fence::FenceRef>,
    staged: Option<Arc<super::list::a8_copy::Copy>>,
    segments: &[SignalSegment<'_>],
    mark: Option<crate::frame::PresentMark>,
    feed: QueuedFeed,
) -> Result<Option<(VkSemaphore, u64)>, VkResult> {
    let ordered = !fences.is_empty() || segments.iter().any(|s| !s.signals.is_empty());
    submit_inner(lane, cmds, waits, segments, ordered, fences, false, staged, true, mark, Some(feed))
}

pub(crate) fn submit_present(
    lane: usize,
    waits: &[(VkSemaphore, u64)],
    fences: Vec<super::fence::FenceRef>,
    feed: QueuedFeed,
) -> Result<Option<(VkSemaphore, u64)>, VkResult> {
    let seg = [SignalSegment { cmd_end: 0, signals: &[] }];
    submit_inner(lane, Batch::default(), waits, &seg, !fences.is_empty(), fences, true, None, false, None, Some(feed))
}

fn can_inline_prologue(
    lane_is_dma: bool,
    lane: usize,
    must_graphics: bool,
    lane_idle: bool,
    inline_always: bool,
) -> bool {
    !lane_is_dma
        && ((must_graphics && lane == GRAPHICS)
            || (!must_graphics && (lane_idle || inline_always)))
}

#[allow(clippy::too_many_arguments)]
fn submit_inner(
    lane: usize,
    mut batch: Batch,
    waits: &[(VkSemaphore, u64)],
    segments: &[SignalSegment<'_>],
    ordered_completion: bool,
    wait_fences: Vec<super::fence::FenceRef>,
    present: bool,
    staged: Option<Arc<super::list::a8_copy::Copy>>,
    title: bool,
    mark: Option<crate::frame::PresentMark>,
    feed: Option<QueuedFeed>,
) -> Result<Option<(VkSemaphore, u64)>, VkResult> {
    let Some(vk) = backend::get() else {
        return Ok(None);
    };
    let cmds = batch.cmds.as_slice();
    let has_signals = segments.iter().any(|s| !s.signals.is_empty());
    super::readback::submitting(cmds);
    let _named = super::sends::naming(if present {
        super::sends::Kind::Present
    } else if cmds.is_empty() && staged.is_none() && has_signals {
        super::sends::Kind::Signal
    } else {
        super::sends::Kind::Title
    });
    let clocks = &vk.clocks;
    let lane = lane.min(clocks.lanes.len() - 1);
    let prefixed;
    let transient = staged.as_ref().map(|copy| copy.record(lane)).transpose()?;
    let submission_cmds = if let Some(work) = &transient {
        prefixed = std::iter::once(work.cmd).chain(cmds.iter().copied()).collect::<Vec<_>>();
        &prefixed[..]
    } else {
        cmds
    };
    let lane_sem = clocks.lanes[lane].sem;
    let needs_prologue = submission_reads_title(submission_cmds, present);

    let mut inline_prologue: Option<Inline<RecordedPrologue, PrologueGuard>> = None;
    let mut standalone_streamed = None;

    if needs_prologue {
        crate::d3d12x::textures::prepare_pending_unlocked();
        crate::d3d12x::bindless_split::sync_table_writes();

        let p = clocks.lock_prologue();
        crate::d3d12x::bindless_split::sync_table_writes();
        let (work, wait_urgent_batch) = collect_images(Vec::new());
        let compacts = crate::d3d12x::textures::take_compactions();
        let has_work = !work.is_empty()
            || !compacts.is_empty()
            || crate::d3d12x::streamed::queued()
            || crate::pager_vram::staged()
            || pending_commits(wait_urgent_batch);
        if has_work {
            let done = completed_lanes(clocks);
            let must_graphics = work.needs_graphics();
            let lane_idle = done[lane] >= LAST[lane].load(Ordering::Acquire);
            let can_inline = can_inline_prologue(
                vk.lane_is_dma(lane),
                lane,
                must_graphics,
                lane_idle,
                !super::queue::card_waits_running(),
            );
            let standalone = if !can_inline {
                Some(if must_graphics { GRAPHICS } else { work_lane(clocks, &done, lane) })
            } else if title
                && lane == GRAPHICS
                && !lane_idle
                && !must_graphics
                && waits.is_empty()
                && vk.ctx.host().gfx11_0()
            {
                let compute = work_lane(clocks, &done, lane);
                (compute != GRAPHICS && done[compute] >= clocks.lanes[compute].claimed.load(Ordering::Acquire))
                    .then_some(compute)
            } else {
                None
            };
            let target = standalone.unwrap_or(lane);
            let work = record_prologue_cmd(vk, p, target, done[target], work, compacts, Tail::Prologue(wait_urgent_batch), #[cfg(feature = "frame-work")] mark)?;
            if standalone.is_some() {
                standalone_streamed = Some(submit_standalone_prologue(clocks, vk, target, work, None, mark)?);
            } else {
                inline_prologue = Some(work);
            }
        }
    }
    if let Some(streamed) = standalone_streamed {
        streamed_submitted(streamed);
    }

    let feed = feed.map(|batch| batch.for_submission(inline_prologue.is_some()));
    let (mut lane_last, card_waits) = match hold_title_lane(vk, &clocks.lanes[lane], needs_prologue, feed) {
        Ok(ready) => ready,
        Err(res) => {
            return Err(inline_prologue.map_or(res, |work| work.unsent(clocks, lane, res)));
        }
    };

    let mut all_waits = SmallVec::<[(VkSemaphore, u64); 4]>::from_slice(waits);
    let mirrored = crate::d3d12x::bindless_split::mirrored();
    let mut prologue_wait = 0;
    let mut reading = 0;
    let mut barrier = None;
    if (needs_prologue || mirrored) && inline_prologue.is_none() {
        let point = PROLOGUE_LAST.load(Ordering::Acquire);
        if point > clocks.lanes[lane].waited_prologue.load(Ordering::Relaxed)
            && prologue_pending(vk, clocks.prologue_sem, point)
        {
            if clocks.lanes[lane].ran_prologue(point) && !vk.lane_is_dma(lane)
                && (submission_cmds.is_empty() || { barrier = vk.lane_barrier_cmd(lane); barrier.is_some() })
            {
                prologue_wait = point;
            } else if lane == GRAPHICS && mirrored && !present && staged.is_none()
                && (title || submission_cmds.is_empty())
                && clocks.readable_at.load(Ordering::Acquire) == point
                && !super::queue::card_waits_running()
                && let Some(sem) = clocks.readable
            {
                if clocks.graphics_read.load(Ordering::Relaxed) < point {
                    reading = point;
                    all_waits.push((sem, point));
                }
            } else {
                all_waits.push((clocks.prologue_sem, point));
                prologue_wait = point;
            }
        }
    }
    if needs_prologue || mirrored {
        all_waits.extend(urgent_pending(clocks, vk));
    }
    if submission_cmds.is_empty() {
        // Its signals come after everything the lane was sent before, without a wait.
        all_waits.retain(|&mut (sem, _)| sem != lane_sem);
    }
    let followed;
    let submission_cmds = if let Some(barrier) = barrier {
        followed = std::iter::once(barrier).chain(submission_cmds.iter().copied()).collect::<Vec<_>>();
        &followed[..]
    } else {
        submission_cmds
    };
    let value = *lane_last + 1;
    let last_signals_raw = segments.last().map_or(&[][..], |s| s.signals);
    let mut last_signals = SmallVec::<[(VkSemaphore, u64); 2]>::from_slice(last_signals_raw);
    last_signals.push((lane_sem, value));
    let mut submit_segments = SmallVec::<[backend::SubmitSegment<'_>; 4]>::with_capacity(segments.len().max(1));
    if segments.len() <= 1 {
        submit_segments.push(backend::SubmitSegment {
            cmds: submission_cmds,
            signals: &last_signals,
        });
    } else {
        let prefix = usize::from(transient.is_some()) + usize::from(barrier.is_some());
        let mut start = 0usize;
        let last_idx = segments.len() - 1;
        for (i, seg) in segments.iter().enumerate() {
            let end = (seg.cmd_end + prefix).min(submission_cmds.len());
            let seg_cmds = &submission_cmds[start..end];
            let seg_signals = if i == last_idx { &last_signals[..] } else { seg.signals };
            submit_segments.push(backend::SubmitSegment { cmds: seg_cmds, signals: seg_signals });
            start = end;
        }
    }

    let clock_held = if !cmds.is_empty() && !CLOCK_IN_FLIGHT.is_empty() {
        let (clock_waits, held) = CLOCK_IN_FLIGHT.begin(cmds, lane);
        for (other, &pt) in clock_waits.iter().enumerate() {
            if pt != 0
                && let Some(clock) = clocks.lanes.get(other)
            {
                if let Some((_, value)) = all_waits.iter_mut().find(|(sem, _)| *sem == clock.sem) {
                    *value = (*value).max(pt);
                } else {
                    all_waits.push((clock.sem, pt));
                }
            }
        }
        held
    } else {
        Vec::new()
    };

    let sent_res;
    let mut inline_retire = None;
    let mut inline_streamed = None;
    clocks.lanes[lane].claimed.store(value, Ordering::Release);

    if let Some(Inline { mut p, mut rec }) = inline_prologue {
        let prev = p.last;
        let point = prev + 1;
        let mut p_waits = SmallVec::<[(VkSemaphore, u64); 2]>::new();
        if !rec.follows && prologue_pending(vk, clocks.prologue_sem, prev) {
            p_waits.push((clocks.prologue_sem, prev));
        }
        p_waits.extend(urgent_pending(clocks, vk));
        let p_signals = [(clocks.prologue_sem, point)];
        let ready = clocks.readable.filter(|_| {
            title && mirrored && rec.descriptors_only && lane != GRAPHICS && !vk.lane_is_dma(lane)
                && !cmds.is_empty() && staged.is_none() && !super::queue::card_waits_running()
                && all_waits.iter().any(|&(sem, at)| sem == clocks.lanes[GRAPHICS].sem && at != 0)
        });
        crate::host_rt::submitting(lane, cmds, value);
        let scheduled = vk.queue_submit2_with_prologue(
            lane,
            std::slice::from_ref(&rec.cmd),
            &p_waits,
            &p_signals,
            ready.map(|sem| (sem, point)),
            &submit_segments,
            &all_waits,
            ordered_completion,
            &card_waits,
            title,
            mark,
        );
        let released = matches!(scheduled, Ok(true));
        sent_res = scheduled.map(|_| ());
        if let Err(res) = sent_res {
            clocks.lanes[lane].claimed.store(*lane_last, Ordering::Release);
            drop(lane_last);
            CLOCK_IN_FLIGHT.finish(&clock_held, lane, value, false);
            return Err(Inline { rec, p }.unsent(clocks, lane, res));
        }
        *lane_last = value;
        LAST[lane].store(value, Ordering::Release);
        p.last = point;
        if released {
            clocks.readable_at.store(point, Ordering::Release);
        }
        PROLOGUE_LAST.store(point, Ordering::Release);
        clocks.lanes[lane].own_prologue.store(point, Ordering::Release);
        p.lanes[lane].spare.push((rec.cmd, value));
        for c in &mut rec.compacts {
            c.mark_submitted();
        }
        inline_streamed = Some(Streamed { recorded: rec.streamed.take(), lane, value });
        drop(lane_last);
        drop(p);
        clear_urgent_init_pending(&rec.inits);
        inline_retire = Some((rec.inits, rec.used, rec.compacts, rec.commits, rec.vram));
    } else {
        crate::host_rt::submitting(lane, cmds, value);
        sent_res = vk.queue_submit_title_batch(
            lane, &submit_segments, &all_waits, &card_waits, ordered_completion, title, mark,
        );
        if sent_res.is_ok() {
            *lane_last = value;
            LAST[lane].store(value, Ordering::Release);
            if reading != 0 && !submission_cmds.is_empty() {
                clocks.graphics_read.store(reading, Ordering::Relaxed);
            }
            if prologue_wait != 0 && !submission_cmds.is_empty() {
                clocks.lanes[lane].waited_prologue.store(prologue_wait, Ordering::Relaxed);
            }
        } else {
            clocks.lanes[lane].claimed.store(*lane_last, Ordering::Release);
        }
        drop(lane_last);
    }
    drop(submit_segments);

    if sent_res.is_ok() {
        batch.sent = Some((lane, value));
    }
    CLOCK_IN_FLIGHT.finish(&clock_held, lane, value, sent_res.is_ok());
    if let Some(retire) = inline_retire {
        retire_submitted(retire);
    }
    if let Some(streamed) = inline_streamed {
        streamed_submitted(streamed);
    }
    sent_res?;
    if let Some(work) = transient {
        let mut points = [0; LANES];
        points[lane] = value;
        push_retired(Retired {
            points,
            _thing: Box::new(work),
        });
    }
    let sent = (lane_sem, value);
    crate::vk::dlssg::submitted(cmds, sent);
    super::readback::on_submitted(cmds, sent);
    if super::readback::needs_reaper() {
        wake_reaper();
    }
    let retiles = if vk.lane_is_dma(lane) { retiles_after(cmds) } else { Vec::new() };
    drop(batch);
    let result = if !retiles.is_empty() {
        flush_after_dma(clocks, vk, lane, retiles, sent).map(|()| Some(sent))
    } else {
        Ok(Some(sent))
    };
    super::fence::track_submitted_fences(wait_fences, Some(sent));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prologue_allocation_stops_on_pool_failure_and_reuses_a_pool_after_buffer_failure() {
        use crate::vk::ffi::{VK_ERROR_OUT_OF_DEVICE_MEMORY, VK_ERROR_OUT_OF_HOST_MEMORY};

        let mut p = Commands::default();
        let pool_failed = p.take_command(0, || Err(VK_ERROR_OUT_OF_HOST_MEMORY), |_| panic!("no pool"), |_| unreachable!());
        assert_eq!(pool_failed, Err(VK_ERROR_OUT_OF_HOST_MEMORY));

        let buffer_failed = p.take_command(0, || Ok(42), |_| Err(VK_ERROR_OUT_OF_DEVICE_MEMORY), |_| unreachable!());
        assert_eq!(buffer_failed, Err(VK_ERROR_OUT_OF_DEVICE_MEMORY));
        let retry = p.take_command(0, || panic!("pool already allocated"), |pool| {
            assert_eq!(pool, 42);
            Ok(17)
        }, |_| unreachable!());
        assert_eq!(retry, Ok(17));
    }

    #[test]
    fn a_failed_prologue_reset_never_hands_out_the_buffer_or_touches_in_flight_work() {
        use crate::vk::ffi::VK_ERROR_DEVICE_LOST;

        let mut p = Commands { pool: 42, spare: vec![(22, 8), (23, 7)] };
        let failed = p.take_command(7, || unreachable!(), |_| unreachable!(), |cmd| {
            assert_eq!(cmd, 23);
            Err(VK_ERROR_DEVICE_LOST)
        });
        assert_eq!(failed, Err(VK_ERROR_DEVICE_LOST));
        assert_eq!(p.take_command(7, || unreachable!(), |_| unreachable!(), |_| Ok(())), Ok(23));
        assert_eq!(p.spare, [(22, 8)]);
    }

    #[test]
    fn an_inline_prologue_unwound_lets_its_recording_go_before_the_lock() {
        struct Says(&'static str, Arc<Mutex<Vec<&'static str>>>);
        impl Drop for Says {
            fn drop(&mut self) {
                self.1.lock().unwrap().push(self.0);
            }
        }
        let said = Arc::new(Mutex::new(Vec::new()));
        let inline = Some(Inline {
            p: Says("clocks.prologue let go", said.clone()),
            rec: Says("recording let go", said.clone()),
        });
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _held = inline;
            panic!("between the recording and the submission");
        }));
        assert!(unwound.is_err());
        assert_eq!(
            *said.lock().unwrap(),
            ["recording let go", "clocks.prologue let go"]
        );
    }

    #[test]
    fn a_list_before_a_prologue_is_pending_until_its_lane_completes_that_point() {
        let mut before = [0u64; LANES];
        assert!(!pending_before(&before, &[0; LANES]), "nothing sent before it");
        before[1] = 7;
        let mut done = [u64::MAX; LANES];
        done[1] = 6;
        assert!(pending_before(&before, &done));
        done[1] = 7;
        assert!(!pending_before(&before, &done));
    }

    #[test]
    fn cancellation_releases_only_the_unsubmitted_use() {
        let cmd = 0xD62B_1001;
        let sent = deferred(&[cmd]);
        let canceled = deferred(&[cmd]);
        sent.submitted(0, (0, 42));
        assert_eq!(passed_points(&[cmd]), Err(()));
        drop(canceled);
        assert_eq!(passed_points(&[cmd]).unwrap()[0], 42);
        discarded(&[cmd]);
    }

    fn record_points(points: &mut Lists, cmds: &[VkCommandBuffer], lane: usize, value: u64) -> Vec<(VkCommandBuffer, Points)> {
        cmds.iter().filter_map(|&cmd| points.entry(cmd).or_default().submitted(lane, value).map(|p| (cmd, p))).collect()
    }

    fn submitted_points(points: &Lists, cmds: &[VkCommandBuffer]) -> Points {
        let mut last = [0; LANES];
        for list in cmds.iter().filter_map(|cmd| points.get(cmd)) {
            extend_points(&mut last, &list.sent);
        }
        last
    }

    #[test]
    fn completion_keeps_an_earlier_submission_on_another_lane() {
        let cmd = 1;
        let mut points = Lists::new();
        record_points(&mut points, &[cmd], 0, 9);
        record_points(&mut points, &[cmd], 1, 5);
        let last = submitted_points(&points, &[cmd]);
        assert_eq!(last[..2], [9, 5]);
        assert!(last[0] > 8 && last[1] <= 5, "only the second lane has completed");
        assert!(last[0] <= 9 && last[1] <= 5, "both lanes have completed");
    }

    #[test]
    fn a_second_lane_is_told_with_the_points_held_on_the_first_and_whether_they_were_reached() {
        let cmd = 1;
        let mut points = Lists::new();
        assert!(
            record_points(&mut points, &[cmd], 0, 9).is_empty(),
            "a first lane"
        );
        assert!(
            record_points(&mut points, &[cmd], 0, 10).is_empty(),
            "the same lane again"
        );
        let second = record_points(&mut points, &[cmd, 2], 1, 5);
        assert_eq!(
            second.len(),
            1,
            "only the buffer that held a point on another lane"
        );
        let (told, before) = second[0];
        assert_eq!(told, cmd);
        assert_eq!(before[..2], [10, 0]);
        assert!(
            record_points(&mut points, &[cmd], 0, 11).is_empty(),
            "back on a lane it holds a point on"
        );
        assert_eq!(
            unfinished_elsewhere(&before, 1, |_| 9),
            [(0, 10, 9)],
            "lane 0 had reached 9 of 10"
        );
        assert!(unfinished_elsewhere(&before, 1, |_| 10).is_empty());
    }

    #[test]
    fn completion_combines_latest_points_for_the_selected_buffers() {
        let mut points = Lists::new();
        record_points(&mut points, &[1, 2], 0, 8);
        record_points(&mut points, &[1], 0, 9);
        record_points(&mut points, &[2], 0, 10);
        record_points(&mut points, &[3], 1, 12);
        assert_eq!(submitted_points(&points, &[1, 2, 4])[..2], [10, 0]);
    }

    #[test]
    fn prologue_wait_needed_skips_completed_points_and_caches_progress() {
        let cached = AtomicU64::new(0);
        let reads = std::cell::Cell::new(0u32);
        let read = |val: u64| {
            reads.set(reads.get() + 1);
            val
        };
        assert!(!prologue_wait_needed(0, &cached, || panic!("zero never reads")));
        assert!(prologue_wait_needed(5, &cached, || read(3)));
        assert_eq!((cached.load(Ordering::Acquire), reads.get()), (3, 1));
        assert!(!prologue_wait_needed(3, &cached, || panic!("cached point must not read")));
        assert!(!prologue_wait_needed(5, &cached, || read(5)));
        assert_eq!((cached.load(Ordering::Acquire), reads.get()), (5, 2));
        assert!(!prologue_wait_needed(5, &cached, || panic!("cached 5 must not read")));
    }

    #[test]
    fn take_work_a_notice_comes_with_its_images_init_or_after_it() {
        let q = UrgentQueue::new();
        q.push(UrgentItem { job: 3, slot: None });
        let (_, batch) = q.pop_batch(1, 1, std::time::Duration::ZERO);
        let created = std::cell::Cell::new(vec![3, 5]);
        let mut published = false;
        let (jobs, inits) = q.collect(batch, || {
            if published {
                created.set(vec![3, 5, 7]);
                return (vec![7], false);
            }
            published = true;
            q.finish_batch(batch);
            (vec![3], true)
        }, || created.take());
        assert_eq!(jobs, [3, 7]);
        assert_eq!(inits, [3, 5, 7]);
    }

    #[test]
    fn open_snapshot_blocks_recording_and_closed_after_born_only() {
        let mut entries = vec![(30, RECORDING), (10, 50), (40, 200), (20, 100)];
        OpenSnapshot::build(&mut entries);
        let snap = OpenSnapshot { watermark: 40, entries };

        assert!(snap.is_clear(1, 9));
        assert!(!snap.is_clear(49, 10));
        assert!(snap.is_clear(50, 10));
        assert!(snap.is_clear(60, 19));
        assert!(!snap.is_clear(99, 20));
        assert!(snap.is_clear(100, 20));
        assert!(!snap.is_clear(100, 30));
        assert!(!snap.is_clear(1_000_000, 35));
        assert!(!snap.is_clear(u64::MAX, 41));
    }

    #[test]
    fn snapshot_open_keeps_cross_shard_continuation() {
        let cmd_low: VkCommandBuffer = (1..=LIST_SHARDS * 4)
            .map(|i| 0x2195_1000 + (i << 6))
            .find(|&c| list_shard_index(c) == 0)
            .expect("shard 0 handle");
        let cmd_high: VkCommandBuffer = (1..=LIST_SHARDS * 4)
            .map(|i| 0x2195_2000 + (i << 6))
            .find(|&c| list_shard_index(c) == LIST_SHARDS - 1)
            .expect("last shard handle");

        // 1. Deterministic proof: at the exact moment `snapshot_open` is about to acquire the last
        // shard, shard 0 must still be locked so a continuation cannot be inserted on shard 0 while
        // its predecessor on shard 15 is removed. (Under the old per-shard scan, shard 0 was already
        // unlocked here and inserting the continuation + discarding cmd_high would make the snapshot
        // miss both recordings.)
        let start_a = opened(cmd_high);
        let born = now();
        let max_turn = OPENED.load(Ordering::Acquire);
        let checked_last = std::rc::Rc::new(std::cell::Cell::new(false));
        let checked_in_hook = checked_last.clone();
        BEFORE_SNAPSHOT_SHARD.with(|hook| {
            hook.replace(Some(Box::new(move |shard| {
                if shard == LIST_SHARDS - 1 {
                    checked_in_hook.set(true);
                    assert!(
                        LISTS[0].0.try_lock().is_err(),
                        "shard 0 must stay locked while snapshot_open advances to the last shard"
                    );
                }
            })));
        });
        let mut scratch = Vec::new();
        let snap = snapshot_open(&mut scratch);
        BEFORE_SNAPSHOT_SHARD.with(|hook| {
            hook.replace(None);
        });
        assert!(checked_last.get(), "snapshot_open must visit the last shard");
        assert!(
            !snap.is_clear(born, max_turn),
            "open recording on last shard must block retirement"
        );

        // 2. Concurrent continuation handoff: A on shard 15 closes and continues as B on shard 0
        // inheriting A's list_start, then A is discarded while B remains open.
        let done = Arc::new(AtomicBool::new(false));
        let snapshots = Arc::new(AtomicUsize::new(0));
        let done_reader = Arc::clone(&done);
        let snaps_reader = Arc::clone(&snapshots);
        let reader = std::thread::spawn(move || {
            let mut scratch = Vec::new();
            while !done_reader.load(Ordering::Acquire) || snaps_reader.load(Ordering::Acquire) < 10 {
                let snap = snapshot_open(&mut scratch);
                assert!(
                    !snap.is_clear(born, max_turn),
                    "retirement allowed while cross-shard continuation is still live"
                );
                snaps_reader.fetch_add(1, Ordering::Release);
                scratch = snap.entries;
            }
        });
        let mut rounds = 0usize;
        while rounds < 200 || snapshots.load(Ordering::Acquire) < 10 {
            let _ = closed(cmd_high);
            let _ = opened_in(cmd_low, Some(start_a));
            discarded(&[cmd_high]);
            let _ = closed(cmd_low);
            let _ = opened_in(cmd_high, Some(start_a));
            discarded(&[cmd_low]);
            rounds += 1;
        }
        done.store(true, Ordering::Release);
        reader.join().unwrap();
        assert!(snapshots.load(Ordering::Acquire) >= 10);
        discarded(&[cmd_low, cmd_high]);
    }

    #[test]
    fn promote_pending_since_defers_blocked_and_promotes_clear_items() {
        let mut entries = vec![(10, 50), (25, RECORDING)];
        OpenSnapshot::build(&mut entries);
        let snap = OpenSnapshot { watermark: 30, entries };

        let dropped = Arc::new(AtomicUsize::new(0));
        struct DropCount(Arc<AtomicUsize>);
        impl Drop for DropCount {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let mut pending = vec![
            PendingSince { born: 50, max_turn: 15, thing: Box::new(DropCount(Arc::clone(&dropped))) },
            PendingSince { born: 49, max_turn: 15, thing: Box::new(DropCount(Arc::clone(&dropped))) },
            PendingSince { born: 100, max_turn: 25, thing: Box::new(DropCount(Arc::clone(&dropped))) },
            PendingSince { born: 100, max_turn: 31, thing: Box::new(DropCount(Arc::clone(&dropped))) },
        ];
        let mut points = [0u64; LANES];
        points[0] = 77;
        let mut promoted = Vec::new();
        promote_pending_since_with(&mut pending, &snap, points, &mut promoted);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].points[0], 77);
        assert_eq!(pending.len(), 3);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        promoted.clear();
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_sweep_promotes_behind_a_submit_in_flight_when_the_thing_was_let_go() {
        let lanes = vec![
            LaneState::new(0, 4),
            LaneState::new(0, 9),
        ];
        let pending = Mutex::new(Vec::new());
        let count = AtomicUsize::new(0);
        let _in_flight = lanes[0].lock.lock().unwrap();
        lanes[0].claimed.store(5, Ordering::Release);
        let freed = Arc::new(AtomicBool::new(false));
        pending.lock().unwrap().push(PendingSince { born: 0, max_turn: 0, thing: Box::new(Held(freed.clone())) });
        count.store(1, Ordering::SeqCst);
        let snapshot = OpenSnapshot { watermark: 0, entries: Vec::new() };
        let mut promoted = Vec::new();
        promote_clear(&pending, &count, &snapshot, &lanes, &mut promoted);
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].points[0], 5, "promoted behind the point the submission in flight signals");
        assert_eq!(promoted[0].points[1], 9);
        assert_eq!(count.load(Ordering::SeqCst), 0);
        let mut at = [u64::MAX; LANES];
        at[0] = 4;
        let mut dead = Vec::new();
        extract_completed(&mut promoted, &at, &mut dead);
        assert!(dead.is_empty(), "freed before the card passed the submission in flight");
        at[0] = 5;
        extract_completed(&mut promoted, &at, &mut dead);
        dead.clear();
        assert!(freed.load(Ordering::SeqCst) && promoted.is_empty());
    }

    #[test]
    fn a_sweep_with_nothing_to_promote_takes_no_lane_lock() {
        let lanes = vec![LaneState::new(0, 4)];
        let _in_flight = lanes[0].lock.lock().unwrap();
        let pending = Mutex::new(vec![PendingSince { born: 0, max_turn: 1, thing: Box::new(()) }]);
        let count = AtomicUsize::new(1);
        let mut entries = vec![(1, RECORDING)];
        OpenSnapshot::build(&mut entries);
        let snapshot = OpenSnapshot { watermark: 1, entries };
        let mut promoted = Vec::new();
        promote_clear(&pending, &count, &snapshot, &lanes, &mut promoted);
        assert!(promoted.is_empty());
        assert_eq!(pending.lock().unwrap().len(), 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn extract_completed_splits_ready_items_and_keeps_pending_alive() {
        let mut p1 = [0u64; LANES];
        p1[0] = 5;
        let mut p2 = [0u64; LANES];
        p2[0] = 10;
        let mut p3 = [0u64; LANES];
        p3[0] = 5;
        p3[1] = 3;

        let mut retired = vec![
            Retired { points: p1, _thing: Box::new(1u32) },
            Retired { points: p2, _thing: Box::new(2u32) },
            Retired { points: p3, _thing: Box::new(3u32) },
        ];
        let mut done = [0u64; LANES];
        done[0] = 5;
        done[1] = 2;
        let mut dead = Vec::new();
        extract_completed(&mut retired, &done, &mut dead);
        assert_eq!(dead.len(), 1);
        assert_eq!(retired.len(), 2);

        done[1] = 3;
        dead.clear();
        extract_completed(&mut retired, &done, &mut dead);
        assert_eq!(dead.len(), 1);
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].points[0], 10);
    }

    struct Held(Arc<AtomicBool>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn take_retired(flag: &Arc<AtomicBool>) -> Vec<Retired> {
        let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
        let mut ours = Vec::new();
        let mut i = 0;
        while i < retired.len() {
            let carries = retired[i]
                ._thing
                .downcast_ref::<Vec<Vec<Box<dyn Any + Send>>>>()
                .is_some_and(|held| {
                    held.iter().flatten().any(|t| {
                        t.downcast_ref::<Held>()
                            .is_some_and(|h| Arc::ptr_eq(&h.0, flag))
                    })
                });
            if carries {
                ours.push(retired.swap_remove(i));
            } else {
                i += 1;
            }
        }
        RETIRED_COUNT.store(retired.len(), Ordering::SeqCst);
        ours
    }

    fn all_done(ours: &mut Vec<Retired>, done: u64) -> bool {
        let mut at = [u64::MAX; LANES];
        at[0] = done;
        let mut dead = Vec::new();
        extract_completed(ours, &at, &mut dead);
        ours.is_empty()
    }

    #[test]
    fn what_a_list_holds_outlives_its_reset_and_its_queue_and_goes_once_the_card_passes_it() {

        let cmd: VkCommandBuffer = 0xD174_8001;
        let dropped = Arc::new(AtomicBool::new(false));
        let turn = opened(cmd);
        hold(cmd, Held(dropped.clone()));
        closed(cmd);
        let batch = deferred(&[cmd]);
        abandoned(cmd, turn);
        assert!(
            !dropped.load(Ordering::SeqCst),
            "a reset while queued dropped what the list holds"
        );
        assert!(
            take_retired(&dropped).is_empty(),
            "a reset while queued retired what the list holds"
        );
        batch.submitted(0, (0, 7));
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the submit dropped what the list holds"
        );
        let mut ours = take_retired(&dropped);
        assert_eq!(
            ours.len(),
            1,
            "the submit of a reset list retires what it holds, once"
        );
        let point = ours[0].points[0];
        assert!(
            point >= 7,
            "retired before the lane point it was sent to: {point}"
        );
        assert!(!all_done(&mut ours, point - 1));
        assert!(
            !dropped.load(Ordering::SeqCst),
            "dropped before the card passed its point"
        );
        assert!(all_done(&mut ours, point));
        assert!(
            dropped.load(Ordering::SeqCst),
            "kept after the card passed its point"
        );
        discarded(&[cmd]);

        let cmd: VkCommandBuffer = 0xD174_8002;
        let dropped = Arc::new(AtomicBool::new(false));
        opened(cmd);
        hold(cmd, Held(dropped.clone()));
        closed(cmd);
        let batch = deferred(&[cmd]);
        batch.submitted(0, (0, 7));
        assert!(
            take_retired(&dropped).is_empty(),
            "the submit retired what a live list holds"
        );
        discarded(&[cmd]);
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the allocator's reset dropped what the list holds"
        );
        let mut ours = take_retired(&dropped);
        assert_eq!(ours.len(), 1);
        let point = ours[0].points[0];
        assert!(point >= 7);
        assert!(!all_done(&mut ours, point - 1));
        assert!(all_done(&mut ours, point));
        assert!(dropped.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod submission_observer_tests {
    use super::*;

    #[test]
    fn active_lane_points_observes_claimed_without_blocking() {
        let lanes = vec![
            LaneState::new(0, 4),
            LaneState::new(0, 9),
        ];
        let _guard = lanes[0].lock.lock().unwrap();
        lanes[0].claimed.store(5, Ordering::Release);
        // Must return immediately while lane[0].lock is still held, and see the claimed point 5.
        let points = active_lane_points(&lanes);
        assert_eq!(points[0], 5);
        assert_eq!(points[1], 9);
    }

    #[test]
    fn a_lane_waits_for_no_prologue_it_ran_itself() {
        let lane = LaneState::new(0, 0);
        assert!(!lane.ran_prologue(0) && !lane.ran_prologue(1), "no prologue of its own yet");
        lane.own_prologue.store(3, Ordering::Release);
        assert!(lane.ran_prologue(2) && lane.ran_prologue(3));
        assert!(!lane.ran_prologue(4), "another lane's newer prologue is waited for");
    }
}

#[cfg(test)]
mod lanes_stopped_tests {
    use super::*;

    fn lanes() -> Vec<LaneState> {
        vec![
            LaneState::new(0x1a0e, 7),
            LaneState::new(0x1a0f, 0),
            LaneState::new(0x1a10, 3),
        ]
    }

    #[test]
    fn every_lane_is_held_and_those_that_submitted_give_their_last_point() {
        let lanes = lanes();
        let mut given = None;
        stopped(&lanes, &mut |points| {
            assert!(lanes.iter().all(|lane| lane.lock.try_lock().is_err()), "a lane could submit");
            given = Some(points.to_vec());
        });
        assert_eq!(given, Some(vec![(0x1a0e, 7), (0x1a10, 3)]));
        assert!(lanes.iter().all(|lane| lane.lock.try_lock().is_ok()), "the lanes submit again");
    }

    #[test]
    fn the_last_points_are_read_with_no_lane_held_even_by_a_thread_that_holds_its_own() {
        let lanes = lanes();
        let _own = lanes[1].hold();
        let published = [7, 0, 3];
        let read = last_points(&lanes, |lane| {
            let free = |k: usize| lanes[k].lock.try_lock().is_ok();
            assert!(free(0) && free(2), "a lane was held");
            published[lane]
        });
        assert_eq!(read, vec![(0x1a0e, 7), (0x1a10, 3)]);
    }

    #[test]
    fn ring_full_wait_releases_both_feed_mutex_and_lane_submit_lock_without_duplicating_batches() {
        use crate::vk::feed::{Change, Copies, Feed, Flushed, PAGE, Region, SendResult, Title, View, Watch, Written};
        use crate::vk::provider::CardWaits;
        use std::cell::RefCell;
        use std::rc::Rc;

        const FEED_CLOCK: VkSemaphore = 0xfeed;
        const BASE: u64 = 0x10_0000;

        /// Each send's signal value and regions.
        type Sent = Vec<(u64, Vec<(u64, u64)>)>;

        struct RingLimited {
            in_flight: Rc<RefCell<Option<u64>>>,
            sent: Rc<RefCell<Sent>>,
        }
        impl Copies for RingLimited {
            fn budget(&self) -> usize {
                PAGE as usize
            }
            fn send(
                &mut self,
                _: &[u8],
                regions: &[Region],
                zeros: &[(u64, u64)],
                _: &[(VkSemaphore, u64)],
                signal: u64,
            ) -> Result<SendResult, VkResult> {
                if let Some(oldest) = *self.in_flight.borrow() {
                    return Ok(SendResult::Wait(FEED_CLOCK, oldest));
                }
                *self.in_flight.borrow_mut() = Some(signal);
                let mut sent: Vec<(u64, u64)> =
                    regions.iter().map(|r| (r.at, r.len)).collect();
                sent.extend_from_slice(zeros);
                self.sent.borrow_mut().push((signal, sent));
                Ok(SendResult::Ok)
            }
        }
        struct QuietWatch;
        impl Watch for QuietWatch {
            fn written(&mut self, _: &mut crate::vk::feed::WatchRun) -> Written {
                Written::Pages(Vec::new())
            }
        }
        struct StaticTitle;
        impl Title for StaticTitle {
            fn cpu(&self) -> Vec<View> {
                Vec::new()
            }
            fn card(&self, at: u64, end: u64) -> Vec<View> {
                let lo = at.max(BASE);
                let hi = end.min(BASE + 3 * PAGE);
                if lo >= hi {
                    return Vec::new();
                }
                vec![View {
                    at: lo,
                    end: hi,
                    pool: 1,
                    delta: 0u64.wrapping_sub(BASE),
                }]
            }
            fn read(&self, _: u64, offset: u64, out: &mut [u8]) -> Result<bool, VkResult> {
                out.fill((offset / PAGE) as u8 + 1);
                Ok(true)
            }
        }

        let lanes = lanes();
        let in_flight = Rc::new(RefCell::new(None));
        let sent = Rc::new(RefCell::new(Vec::new()));
        let feed = Feed::new(
            RingLimited {
                in_flight: in_flight.clone(),
                sent: sent.clone(),
            },
            QuietWatch,
            FEED_CLOCK,
        );
        let pending = RefCell::new(vec![Change::Given(BASE, 3 * PAGE)]);
        let waited = RefCell::new(Vec::new());

        let coverage = Mutex::new(crate::vk::arena::FeedState::default());
        let batch = QueuedFeed { given: Some(2), covered: 3 };
        let (guard, card_waits) = hold_lane_for_feed(
            &lanes[0],
            true,
            Some((batch, &coverage)),
            &|| {
                let changes = || (std::mem::take(&mut *pending.borrow_mut()), None);
                let held = |then: &mut dyn FnMut(&dyn Title)| then(&StaticTitle);
                match feed.flush(&changes, &|| Ok(Vec::new()), &held)? {
                    Flushed::Ready(point) => Ok(CardWaits::Ready(point.into_iter().collect())),
                    Flushed::Wait(sem, val) => Ok(CardWaits::Wait(sem, val)),
                }
            },
            &|| unreachable!("a fed submission takes its waits from the flush"),
            &|sem, val| {
                assert!(
                    lanes[0].lock.try_lock().is_ok(),
                    "lane submit lock must be unlocked during ring-full wait"
                );
                assert!(
                    !feed.is_locked(),
                    "Feed::inner must be unlocked during ring-full wait"
                );
                assert!(coverage.lock().unwrap().begin(Some(1)).is_some(), "a partial copy covered another lane");
                waited.borrow_mut().push((sem, val));
                assert_eq!(*in_flight.borrow(), Some(val));
                *in_flight.borrow_mut() = None;
                Ok(())
            },
        )
        .unwrap();

        assert!(lanes[0].lock.try_lock().is_err(), "lane lock stays held after Ready");
        drop(guard);
        assert!(lanes[0].lock.try_lock().is_ok());
        assert_eq!(card_waits, [(FEED_CLOCK, 3)]);
        assert_eq!(*waited.borrow(), [(FEED_CLOCK, 1), (FEED_CLOCK, 2)]);
        assert_eq!(
            *sent.borrow(),
            [
                (1, vec![(BASE, PAGE)]),
                (2, vec![(BASE + PAGE, PAGE)]),
                (3, vec![(BASE + 2 * PAGE, PAGE)]),
            ]
        );
        assert_eq!(feed.counts().2.copies, 3);

        for (given, inline, expected) in [(1, false, 3), (3, false, 3), (4, false, 4), (2, true, 4)] {
            let next = QueuedFeed { given: Some(given), covered: if inline { 5 } else { 4 } };
            let (_guard, waits) = hold_lane_for_feed(
                &lanes[1],
                true,
                Some((next.for_submission(inline), &coverage)),
                &|| Ok(CardWaits::Ready(vec![(FEED_CLOCK, 4)])),
                &|| feed.wait().into_iter().collect(),
                &|_, _| unreachable!(),
            ).unwrap();
            assert_eq!(waits, [(FEED_CLOCK, expected)], "submission {given}");
        }
        assert!(coverage.lock().unwrap().begin(Some(5)).is_none());
    }

    #[test]
    fn a_submission_flushes_the_feed_only_when_it_can_read_title_memory_and_always_waits_on_standing_binds() {
        use crate::vk::provider::CardWaits;
        use std::cell::Cell;

        let lanes = lanes();
        let cmd: VkCommandBuffer = 0xC0DE;
        let standing = [(0xB1AD, 3), (0xFEED, 6)];
        let fed = [(0xB1AD, 3), (0xFEED, 7)];
        let cases = [
            ("no commands, no present", &[][..], false, 0, &standing[..]),
            ("present", &[][..], true, 1, &fed[..]),
            ("one command", std::slice::from_ref(&cmd), false, 1, &fed[..]),
        ];
        for (name, cmds, present, want_flushes, want_waits) in cases {
            let flushes = Cell::new(0);
            let waited = Cell::new(0);
            let (guard, card_waits) = hold_lane_for_feed(
                &lanes[0],
                submission_reads_title(cmds, present),
                None,
                &|| {
                    flushes.set(flushes.get() + 1);
                    Ok(CardWaits::Ready(fed.to_vec()))
                },
                &|| {
                    assert!(
                        lanes[0].lock.try_lock().is_err(),
                        "standing waits are read outside the lane lock, case {name}"
                    );
                    standing.to_vec()
                },
                &|_, _| {
                    waited.set(waited.get() + 1);
                    Ok(())
                },
            )
            .unwrap();
            assert!(
                lanes[0].lock.try_lock().is_err(),
                "the lane lock is not held, case {name}"
            );
            drop(guard);
            assert!(lanes[0].lock.try_lock().is_ok(), "the lane lock stays held, case {name}");
            assert_eq!(flushes.get(), want_flushes, "feed flushes, case {name}");
            assert_eq!(waited.get(), 0, "unexpected ring-full wait, case {name}");
            assert_eq!(card_waits, want_waits, "the submission's card waits, case {name}");
        }
    }
}

#[cfg(test)]
mod urgent_lane_tests {
    use super::*;
    use crate::vk::context::{URGENT_MIN_COMPUTE_QUEUES, URGENT_QUEUE_INDEX};

    struct Layout {
        lanes: usize,
        compute: usize,
        urgent: Option<usize>,
    }

    impl Layout {
        fn new(compute: usize, transfer: usize) -> Self {
            let urgent = (compute >= URGENT_MIN_COMPUTE_QUEUES).then_some(1 + URGENT_QUEUE_INDEX as usize);
            Self { lanes: 1 + compute + transfer, compute, urgent }
        }

        fn is_dma(&self, lane: usize) -> bool {
            lane > self.compute
        }
    }

    #[test]
    fn title_compute_queues_never_get_the_urgent_lane() {
        for transfer in [0, 2] {
            for compute in [1, 2, 3, 4, 8] {
                let layout = Layout::new(compute, transfer);
                let mut assigned = vec![0u32; layout.lanes];
                for _ in 0..24 {
                    let lane = pick_lane(QueueKind::Compute, &assigned, |l| layout.is_dma(l), layout.urgent);
                    assert!(!layout.is_dma(lane) && lane != GRAPHICS);
                    assigned[lane] += 1;
                }
                if let Some(u) = layout.urgent {
                    assert_eq!(assigned[u], 0, "{compute} compute queues");
                }
                let title: Vec<u32> = (1..=compute).filter(|&l| Some(l) != layout.urgent).map(|l| assigned[l]).collect();
                let expected = if layout.urgent.is_some() { compute - 1 } else { compute };
                assert_eq!(title.len(), expected);
                assert!(title.iter().max().unwrap() - title.iter().min().unwrap() <= 1, "{compute}: {title:?}");
            }
        }
    }

    #[test]
    fn copy_queues_take_dma_lanes_and_without_them_never_the_urgent_lane() {
        let with_dma = Layout::new(4, 2);
        let assigned = vec![0u32; with_dma.lanes];
        assert!(with_dma.is_dma(pick_lane(QueueKind::Transfer, &assigned, |l| with_dma.is_dma(l), with_dma.urgent)));
        let without = Layout::new(4, 0);
        let mut assigned = vec![0u32; without.lanes];
        for _ in 0..12 {
            let lane = pick_lane(QueueKind::Transfer, &assigned, |l| without.is_dma(l), without.urgent);
            assert_ne!(Some(lane), without.urgent);
            assigned[lane] += 1;
        }
        assert_eq!(pick_lane(QueueKind::Graphics, &assigned, |l| without.is_dma(l), without.urgent), GRAPHICS);
    }

    #[test]
    fn the_mover_and_prologues_stay_off_the_urgent_lane() {
        assert_eq!(mover_lane(5, Some(4)), 3);
        assert_eq!(mover_lane(7, Some(4)), 6);
        assert_eq!(mover_lane(5, None), 4);
        assert_eq!(mover_lane(1, None), GRAPHICS);

        let layout = Layout::new(4, 0);
        let urgent = layout.urgent.unwrap();
        let mut done = [0u64; LANES];
        let mut last = [0u64; LANES];
        for l in 0..layout.lanes {
            last[l] = 10;
            done[l] = 5;
        }
        done[urgent] = 10;
        last[2] = 7;
        let lane = choose_work_lane(layout.lanes, &done, |l| last[l], |l| layout.is_dma(l), layout.urgent, urgent, false);
        assert_ne!(lane, urgent);
        assert_eq!(lane, 2, "the least behind of the usable lanes");
        done[3] = 10;
        assert_eq!(choose_work_lane(layout.lanes, &done, |l| last[l], |l| layout.is_dma(l), layout.urgent, 1, false), 3);
    }

    #[test]
    fn graphics_prologues_can_use_a_busy_compute_lane_without_taking_dma_or_urgent() {
        let layout = Layout::new(4, 2);
        // Graphics has many submissions left. Compute has 5, 2 and 3. Only
        // the reserved lane and both transfer lanes are idle.
        let mut done = [10; LANES];
        done[..4].copy_from_slice(&[0, 5, 8, 7]);
        let pick = |from, prefer| {
            choose_work_lane(layout.lanes, &done, |_| 10, |l| layout.is_dma(l), layout.urgent, from, prefer)
        };
        assert_eq!(pick(GRAPHICS, true), 2);
        assert_eq!(pick(GRAPHICS, false), GRAPHICS);
        assert_eq!(pick(1, true), 1);

        // A single-queue device still makes progress.
        assert_eq!(choose_work_lane(1, &done, |_| 10, |_| false, None, GRAPHICS, true), GRAPHICS);
    }

    #[test]
    fn a_lent_lane_leaves_the_entire_batch_available_to_the_prologue() {
        let q = Arc::new(UrgentQueue::<u32>::new());
        let available = Arc::new(AtomicBool::new(false));
        let slot = Some((0x2000, [7; 8]));
        q.push(UrgentItem { job: 17, slot });
        let worker = {
            let q = Arc::clone(&q);
            let available = Arc::clone(&available);
            std::thread::spawn(move || {
                q.claim_batch(64, 1, std::time::Duration::ZERO, || available.load(Ordering::Acquire).then_some(()))
            })
        };
        q.await_parked(1);
        let (batch, popped) = q.steal();
        assert_eq!(popped, 0);
        assert_eq!(batch.len(), 1);
        assert_eq!((batch[0].job, batch[0].slot), (17, slot));
        available.store(true, Ordering::Release);
        q.push(UrgentItem { job: 18, slot: None });
        let (next, id, ()) = worker.join().unwrap();
        assert_eq!((id, next[0].job), (1, 18));
        q.finish_batch(id);
    }

    #[test]
    fn a_failed_urgent_batch_publishes_the_error_before_either_submit_path_can_continue() {
        use crate::vk::ffi::VK_ERROR_OUT_OF_DEVICE_MEMORY;
        for commits in [false, true] {
            let q = Arc::new(UrgentQueue::<u32>::new());
            let failure = Arc::new(OnceLock::new());
            q.push(UrgentItem { job: 2, slot: None });
            let (_, id) = q.pop_batch(64, 1, std::time::Duration::ZERO);
            // Without commits this was already in flight at steal. With a commit
            // it was popped later, while the submitter was recording.
            let at_steal = if commits { 0 } else { id };
            let waiter = {
                let q = Arc::clone(&q);
                let failure = Arc::clone(&failure);
                std::thread::spawn(move || {
                    q.sync_before_submit(at_steal, commits);
                    failure.get().copied()
                })
            };
            q.await_parked(1);
            publish_failure(&failure, VK_ERROR_OUT_OF_DEVICE_MEMORY, || {}, || {
                assert_eq!(failure.get(), Some(&VK_ERROR_OUT_OF_DEVICE_MEMORY));
                q.finish_batch(id);
            });
            assert_eq!(waiter.join().unwrap(), Some(VK_ERROR_OUT_OF_DEVICE_MEMORY));
        }
    }

    #[test]
    fn a_dirty_retile_sees_failure_when_init_clears_even_if_steal_missed_the_batch() {
        use crate::vk::ffi::VK_ERROR_OUT_OF_DEVICE_MEMORY;
        let q = UrgentQueue::<u32>::new();
        let failure = OnceLock::new();
        let (_, at_steal) = q.steal();
        q.push(UrgentItem { job: 7, slot: None });
        let (_, id) = q.pop_batch(64, 1, std::time::Duration::ZERO);

        let mut observed = None;
        publish_failure(&failure, VK_ERROR_OUT_OF_DEVICE_MEMORY, || {
            // The pending bit has just cleared. A dirty image is eligible
            // even though the batch has yet to wake its waiters.
            assert!(q.has_in_flight(id));
            let (dirty, ()) = q.collect(at_steal, || (vec![7], false), || ());
            q.sync_before_submit(at_steal, false);
            observed = Some((dirty, failure.get().copied()));
        }, || q.finish_batch(id));

        assert_eq!(observed, Some((vec![7], Some(VK_ERROR_OUT_OF_DEVICE_MEMORY))));
    }

    #[test]
    fn urgent_queue_steal_and_batch_cap() {
        let q: UrgentQueue<u32> = UrgentQueue::new();
        for i in 0..10u32 {
            q.push(UrgentItem { job: i, slot: Some((0x1000 + u64::from(i) * 32, [i; 8])) });
        }
        let (b1, id1) = q.pop_batch(4, 1, std::time::Duration::ZERO);
        assert_eq!(id1, 1);
        assert_eq!(b1.iter().map(|x| x.job).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert!(q.has_in_flight(id1));

        let (b2, id2) = q.pop_batch(4, 1, std::time::Duration::ZERO);
        assert_eq!(id2, 2);
        assert_eq!(b2.iter().map(|x| x.job).collect::<Vec<_>>(), vec![4, 5, 6, 7]);

        let (stolen, popped) = q.steal();
        assert_eq!(popped, 2);
        assert_eq!(stolen.iter().map(|x| x.job).collect::<Vec<_>>(), vec![8, 9]);

        let (empty, popped2) = q.steal();
        assert!(empty.is_empty());
        assert_eq!(popped2, 2);

        q.finish_batch(id1);
        assert!(q.has_in_flight(id2));
        q.finish_batch(id2);
        assert!(!q.has_in_flight(id2));
    }

    #[test]
    fn urgent_queue_sync_before_submit_waits_for_popped_batch() {
        let q = Arc::new(UrgentQueue::<u32>::new());
        q.push(UrgentItem { job: 1, slot: None });
        let (_batch, batch_id) = q.pop_batch(64, 1, std::time::Duration::ZERO);
        let (stolen, popped) = q.steal();
        assert!(stolen.is_empty());
        assert_eq!(popped, batch_id);

        let q_wait = Arc::clone(&q);
        let waiter = std::thread::spawn(move || {
            q_wait.sync_before_submit(popped, false);
        });
        q.await_parked(1);
        assert!(!waiter.is_finished(), "must wait until popped urgent batch publishes URGENT_LAST");
        q.finish_batch(batch_id);
        waiter.join().unwrap();
    }

    #[test]
    fn urgent_queue_sync_with_commits_takes_pending_uploads_and_waits_for_newer_batch() {
        let q = Arc::new(UrgentQueue::<u32>::new());
        let (stolen, popped_at_steal) = q.steal();
        assert!(stolen.is_empty());
        assert_eq!(popped_at_steal, 0);

        q.push(UrgentItem { job: 1, slot: Some((0x2000, [1; 8])) });
        let (b1, id1) = q.pop_batch(64, 1, std::time::Duration::ZERO);
        assert_eq!(b1.len(), 1);
        assert_eq!(id1, 1);
        q.push(UrgentItem { job: 2, slot: Some((0x2020, [2; 8])) });

        let q_wait = Arc::clone(&q);
        let waiter = std::thread::spawn(move || q_wait.sync_before_submit(popped_at_steal, true));
        q.await_parked(1);
        assert!(!waiter.is_finished(), "must wait for batch 1 popped after steal() when prologue has commits");
        q.finish_batch(id1);
        assert_eq!(waiter.join().unwrap(), [2]);
        let (remaining, popped) = q.steal();
        assert!(remaining.is_empty());
        assert_eq!(popped, id1);
    }

    #[test]
    fn urgent_queue_coalesces_until_threshold_or_steal() {
        let q = Arc::new(UrgentQueue::<u32>::new());
        let q_w = Arc::clone(&q);
        let (popped_tx, popped_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = popped_tx.send(q_w.pop_batch(64, URGENT_BATCH_IMMEDIATE, std::time::Duration::from_secs(3600)));
        });
        q.push(UrgentItem { job: 99, slot: None });
        q.await_parked(1);
        let (stolen, popped) = q.steal();
        assert_eq!(stolen.len(), 1);
        assert_eq!(popped, 0);
        assert!(popped_rx.try_recv().is_err(), "worker must not pop an empty batch after steal()");

        for i in 0..URGENT_BATCH_IMMEDIATE as u32 {
            q.push(UrgentItem { job: i, slot: None });
        }
        let (batch, id) = popped_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the threshold wakes the worker long before the coalesce window ends");
        worker.join().unwrap();
        assert_eq!(id, 1);
        assert_eq!(batch.len(), URGENT_BATCH_IMMEDIATE);
        q.finish_batch(id);
    }

    #[test]
    fn retired_lane_point_retains_scratch_until_lane_completes() {
        use std::sync::atomic::AtomicBool;
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let mut points = [0; LANES];
        points[1] = 5;
        let mut retired = vec![Retired {
            points,
            _thing: Box::new(DropFlag(Arc::clone(&dropped))),
        }];
        let mut dead = Vec::new();

        let mut done = [10; LANES];
        done[1] = 4;
        extract_completed(&mut retired, &done, &mut dead);
        assert_eq!(retired.len(), 1);
        assert!(dead.is_empty());
        assert!(!dropped.load(Ordering::SeqCst));

        done[1] = 5;
        extract_completed(&mut retired, &done, &mut dead);
        assert!(retired.is_empty());
        assert_eq!(dead.len(), 1);
        dead.clear();
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn clock_order_blocks_cross_lane_until_submit_outcome_and_ignores_failed_submit() {
        use std::sync::mpsc;

        let tracker = Arc::new(ClockOrderTracker::new());
        let clock_cmd: VkCommandBuffer = 0x9001;
        let other_cmd: VkCommandBuffer = 0x9002;
        tracker.record(clock_cmd);
        assert!(!tracker.is_empty());

        // Lane 0 begins submitting `clock_cmd`, holding its outcome undecided.
        let (waits_a0, held_a0) = tracker.begin(&[clock_cmd, other_cmd], 0);
        assert_eq!(waits_a0, [0; LANES]);
        assert_eq!(held_a0.len(), 1);
        assert_eq!(held_a0[0].0, clock_cmd);

        let (wait_tx, wait_rx) = mpsc::channel();
        let lane1_entered = Arc::new(AtomicBool::new(false));
        let t_tracker = Arc::clone(&tracker);
        let t_entered = Arc::clone(&lane1_entered);
        let handle = std::thread::spawn(move || {
            let mut signaled = false;
            let (waits_b, held_b) = t_tracker.begin_with_on_wait(&[clock_cmd], 1, || {
                if !signaled {
                    signaled = true;
                    let _ = wait_tx.send(());
                }
            });
            assert!(signaled, "lane 1 must observe lane 0's busy state and wait");
            t_entered.store(true, Ordering::Release);
            // Lane 0's submit failed, so lane 1 must observe zero wait on lane 0.
            assert_eq!(waits_b, [0; LANES]);
            // Lane 1 succeeds at value 4.
            t_tracker.finish(&held_b, 1, 4, true);
        });

        // Deterministic handshake: worker is proven to have hit the busy-wait branch.
        wait_rx.recv().expect("lane 1 must enter busy wait");
        assert!(!lane1_entered.load(Ordering::Acquire));

        // Lane 0's submit fails: it must not publish value 5 to lane 1.
        tracker.finish(&held_a0, 0, 5, false);
        handle.join().expect("lane 1 thread");
        assert!(lane1_entered.load(Ordering::Acquire));

        // Retrying on lane 0 now waits on lane 1's succeeded point 4 (no cycle).
        let (waits_a1, held_a1) = tracker.begin(&[clock_cmd], 0);
        let mut want = [0; LANES];
        want[1] = 4;
        assert_eq!(waits_a1, want);
        tracker.finish(&held_a1, 0, 6, true);

        // Same-lane replay adds no cross-lane wait beyond lane 1's point 4.
        let (waits_a2, held_a2) = tracker.begin(&[clock_cmd], 0);
        assert_eq!(waits_a2, want);
        tracker.finish(&held_a2, 0, 7, true);

        // Next lane 1 replay waits on lane 0's latest succeeded point 7.
        let (waits_b2, held_b2) = tracker.begin(&[clock_cmd], 1);
        let mut want_b = [0; LANES];
        want_b[0] = 7;
        assert_eq!(waits_b2, want_b);
        tracker.finish(&held_b2, 1, 8, true);

        tracker.remove(&[clock_cmd]);
        assert!(tracker.is_empty());
    }

    #[test]
    fn clock_order_ignores_stale_finish_after_handle_reuse() {
        use std::sync::mpsc;

        let tracker = Arc::new(ClockOrderTracker::new());
        let cmd: VkCommandBuffer = 0x9003;
        tracker.record(cmd);
        let (_, old_held) = tracker.begin(&[cmd], 0);

        // Old recording is retired and the same VkCommandBuffer handle is re-recorded.
        tracker.remove(&[cmd]);
        tracker.record(cmd);
        let (waits_new, new_held) = tracker.begin(&[cmd], 1);
        assert_eq!(waits_new, [0; LANES]);
        assert_ne!(old_held[0].1, new_held[0].1);

        // A concurrent replay on lane 0 must block while lane 1 holds the new recording.
        let (wait_tx, wait_rx) = mpsc::channel();
        let lane0_entered = Arc::new(AtomicBool::new(false));
        let t_tracker = Arc::clone(&tracker);
        let t_entered = Arc::clone(&lane0_entered);
        let handle = std::thread::spawn(move || {
            let mut signaled = false;
            let (waits_replay, held_replay) = t_tracker.begin_with_on_wait(&[cmd], 0, || {
                if !signaled {
                    signaled = true;
                    let _ = wait_tx.send(());
                }
            });
            assert!(signaled, "lane 0 replay must wait while lane 1 holds the new recording");
            t_entered.store(true, Ordering::Release);
            let mut want = [0; LANES];
            want[1] = 7;
            assert_eq!(waits_replay, want);
            t_tracker.finish(&held_replay, 0, 8, true);
        });

        wait_rx.recv().expect("lane 0 replay must enter busy wait");
        // Stale finish from the old recording arrives late: it must neither release the new
        // recording's reservation nor publish its stale lane-0 point.
        tracker.finish(&old_held, 0, 99, true);
        assert!(
            !lane0_entered.load(Ordering::Acquire),
            "stale finish must not unblock waiters of the reused handle"
        );
        {
            let state = tracker.state.lock().unwrap_or_else(|e| e.into_inner());
            let entry = state.map.get(&cmd).expect("reused entry");
            assert_eq!(entry.submitting, 1);
            assert_eq!(entry.points, [0; LANES]);
        }

        // Now lane 1 completes the new recording at point 7, unblocking lane 0 cleanly.
        tracker.finish(&new_held, 1, 7, true);
        handle.join().expect("lane 0 replay thread");
        assert!(lane0_entered.load(Ordering::Acquire));

        tracker.remove(&[cmd]);
        assert!(tracker.is_empty());
    }
}

#[cfg(test)]
mod recording_generation_tests {
    use super::*;

    #[test]
    fn old_submit_cleanup_preserves_a_reused_buffer() {
        for (cmd, allocator_discarded) in [(0x2195_0001, false), (0x2195_0002, true)] {
            let old = opened(cmd);
            let batch = deferred(&[cmd]);
            if allocator_discarded {
                assert!(!recycle(&[cmd], || ()));
            } else {
                abandoned(cmd, old);
            }
            let next = std::rc::Rc::new(std::cell::Cell::new(0));
            let next_in_hook = next.clone();
            let pending = std::rc::Rc::new(std::cell::Cell::new(None));
            let kept = pending.clone();
            BEFORE_END.with(|hook| {
                hook.replace(Some(Box::new(move || {
                    assert!(passed_points(&[cmd]).is_err());
                    discarded(&[cmd]);
                    next_in_hook.set(opened(cmd));
                    super::super::readback::record_pair(cmd, cmd as u64 + 0x100, cmd as u64 + 0x200);
                    kept.set(Some(deferred(&[cmd])));
                })));
            });

            batch.submitted(0, (0, 42));

            let preserved = (
                next.get() > old && turn(cmd) == next.get(),
                super::super::readback::recorded_on(&[cmd]),
                passed_points(&[cmd]).is_err(),
            );
            pending.take().unwrap().submitted(0, (0, 43));
            assert_eq!(passed_points(&[cmd]).unwrap()[0], 43);
            discarded(&[cmd]);

            assert_eq!(
                preserved,
                (true, true, true),
                "allocator discarded: {allocator_discarded}"
            );
        }
    }

    #[test]
    fn cross_shard_cleanup_preserves_reused_clock_and_readback_state() {
        let cmd_a: VkCommandBuffer = 0x2195_0100;
        let cmd_b: VkCommandBuffer = (1..=LIST_SHARDS)
            .map(|i| cmd_a + (i << 6))
            .find(|&c| list_shard_index(c) != list_shard_index(cmd_a))
            .expect("distinct shard handle");

        // 1. Batch::drop across two shards: cmd_a is recycled and reopened right after its shard unlocks.
        let turn_a = opened(cmd_a);
        let turn_b = opened(cmd_b);
        clock_query_recorded(cmd_a);
        let batch = deferred(&[cmd_a, cmd_b]);
        abandoned(cmd_a, turn_a);
        abandoned(cmd_b, turn_b);

        let next_turn = std::rc::Rc::new(std::cell::Cell::new(0));
        let next_in_hook = next_turn.clone();
        BETWEEN_SHARDS.with(|hook| {
            hook.replace(Some(Box::new(move || {
                next_in_hook.set(opened(cmd_a));
                super::super::readback::record_pair(cmd_a, cmd_a as u64 + 0x100, cmd_a as u64 + 0x200);
                clock_query_recorded(cmd_a);
                let (_, held) = CLOCK_IN_FLIGHT.begin(&[cmd_a], 0);
                CLOCK_IN_FLIGHT.finish(&held, 0, 77, true);
            })));
        });
        batch.submitted(0, (0, 42));

        assert!(next_turn.get() > turn_a && turn(cmd_a) == next_turn.get());
        assert!(super::super::readback::recorded_on(&[cmd_a]));
        let (waits, held) = CLOCK_IN_FLIGHT.begin(&[cmd_a], 1);
        assert_eq!(waits[0], 77, "Batch::drop must not erase reused cmd_a clock dependency");
        CLOCK_IN_FLIGHT.finish(&held, 1, 78, true);
        discarded(&[cmd_a, cmd_b]);

        // 2. abandon_list across two shards: same interleaving right after cmd_a's shard unlocks.
        let turn_a = opened(cmd_a);
        let turn_b = opened(cmd_b);
        clock_query_recorded(cmd_a);

        let next_turn = std::rc::Rc::new(std::cell::Cell::new(0));
        let next_in_hook = next_turn.clone();
        BETWEEN_SHARDS.with(|hook| {
            hook.replace(Some(Box::new(move || {
                next_in_hook.set(opened(cmd_a));
                super::super::readback::record_pair(cmd_a, cmd_a as u64 + 0x300, cmd_a as u64 + 0x400);
                clock_query_recorded(cmd_a);
                let (_, held) = CLOCK_IN_FLIGHT.begin(&[cmd_a], 0);
                CLOCK_IN_FLIGHT.finish(&held, 0, 88, true);
            })));
        });
        abandon_list(&mut vec![(cmd_a, turn_a), (cmd_b, turn_b)]);

        assert!(next_turn.get() > turn_a && turn(cmd_a) == next_turn.get());
        assert!(super::super::readback::recorded_on(&[cmd_a]));
        let (waits, held) = CLOCK_IN_FLIGHT.begin(&[cmd_a], 1);
        assert_eq!(waits[0], 88, "abandon_list must not erase reused cmd_a clock dependency");
        CLOCK_IN_FLIGHT.finish(&held, 1, 89, true);
        discarded(&[cmd_a, cmd_b]);
    }

    #[test]
    fn immediate_abandonment_rechecks_generation_after_reuse() {
        let cmd = 0x2195_0003;
        let old = opened(cmd);
        let next = std::rc::Rc::new(std::cell::Cell::new(0));
        let next_in_hook = next.clone();
        let pending = std::rc::Rc::new(std::cell::Cell::new(None));
        let kept = pending.clone();
        BEFORE_END.with(|hook| {
            hook.replace(Some(Box::new(move || {
                discarded(&[cmd]);
                next_in_hook.set(opened(cmd));
                kept.set(Some(deferred(&[cmd])));
            })));
        });

        abandoned(cmd, old);

        let preserved = (
            next.get() > old && turn(cmd) == next.get(),
            passed_points(&[cmd]),
        );
        discarded(&[cmd]);
        assert_eq!(preserved, (true, Err(())));
    }

    #[test]
    fn missing_recording_does_not_authorise_old_cleanup_to_clear_a_new_point() {
        let cmd = 0x2195_0005;
        opened(cmd);
        let batch = deferred(&[cmd]);
        assert!(!recycle(&[cmd], || ()));
        BEFORE_END.with(|hook| {
            hook.replace(Some(Box::new(move || {
                discarded(&[cmd]);
                let new = opened(cmd);
                let batch = deferred(&[cmd]);
                abandoned(cmd, new);
                batch.submitted(0, (0, 43));
                assert_eq!(turn(cmd), 0);
            })));
        });

        batch.submitted(0, (0, 42));

        let point = passed_points(&[cmd]).map(|points| points[0]);
        discarded(&[cmd]);
        assert_eq!(point, Ok(43));
    }

    #[test]
    fn matching_generation_is_cleaned_up_after_submission() {
        let cmd = 0x2195_0004;
        let generation = opened(cmd);
        marked(
            cmd,
            Marked {
                at: 0x2195_1004,
                value: 1,
                wide: false,
            },
        );
        assert_eq!(marks_in(&[cmd]).len(), 1);
        closed(cmd);
        let batch = deferred(&[cmd]);
        abandoned(cmd, generation);

        batch.submitted(0, (0, 42));

        assert!(
            marks_in(&[cmd]).is_empty(),
            "submission cleanup left the recording's mark"
        );
        assert_eq!(
            (turn(cmd), passed_points(&[cmd]).map(|points| points[0])),
            (0, Ok(42))
        );
        discarded(&[cmd]);
    }

    #[test]
    fn inline_prologue_eligibility_respects_dma_graphics_and_idle_rules() {
        let cases = [
            ("dma idle always", true, 5, false, true, true, false),
            ("dma graphics always", true, GRAPHICS, true, true, true, false),
            ("must_graphics on compute", false, 1, true, true, true, false),
            ("must_graphics on graphics busy", false, GRAPHICS, true, false, false, true),
            ("non_graphics busy with inline_always off", false, GRAPHICS, false, false, false, false),
            ("non_graphics busy with inline_always on", false, GRAPHICS, false, false, true, true),
            ("non_graphics idle with inline_always off", false, 1, false, true, false, true),
            ("non_graphics busy compute with inline_always on", false, 1, false, false, true, true),
        ];
        for (name, dma, lane, must_gfx, idle, always, want) in cases {
            assert_eq!(
                can_inline_prologue(dma, lane, must_gfx, idle, always),
                want,
                "case {name}"
            );
        }
    }

    #[test]
    fn batch_push_barrier_and_extend_keep_recordings_aligned_for_drop() {
        let cmd_a = 0x2196_0001;
        let cmd_b = 0x2196_0002;
        let cmd_c = 0x2196_0003;
        let barrier = 0x2196_beef;
        opened(cmd_a);
        opened(cmd_b);
        opened(cmd_c);
        closed(cmd_a);
        closed(cmd_b);
        closed(cmd_c);

        // Case 1: both batches carry recordings with a barrier inserted between them.
        let mut a = deferred(&[cmd_a]);
        let b = deferred(&[cmd_b]);
        a.push_barrier(barrier);
        a.extend(b);
        assert_eq!(&*a, &[cmd_a, barrier, cmd_b]);
        assert_eq!(a.recordings.len(), a.cmds.len());
        assert_eq!(a.recordings[1], (0, 0), "barrier carries sentinel (0, 0) recording");
        assert_ne!(a.recordings[0], (0, 0));
        assert_ne!(a.recordings[2], (0, 0));
        a.submitted(0, (0, 77));
        assert_eq!(passed_points(&[cmd_a]).map(|p| p[0]), Ok(77));
        assert_eq!(passed_points(&[cmd_b]).map(|p| p[0]), Ok(77));

        // Case 2: empty-recordings lhs extended with recorded rhs, then cancelled (unsubmitted drop).
        let mut plain: Batch = vec![0x2196_f00d].into();
        plain.push_barrier(barrier);
        assert!(plain.recordings.is_empty());
        let recorded = deferred(&[cmd_c]);
        plain.extend(recorded);
        assert_eq!(plain.cmds, vec![0x2196_f00d, barrier, cmd_c]);
        assert_eq!(plain.recordings.len(), 3);
        assert_eq!(plain.recordings[0], (0, 0));
        assert_eq!(plain.recordings[1], (0, 0));
        assert_ne!(plain.recordings[2], (0, 0));
        drop(plain);
        assert_eq!(passed_points(&[cmd_c]).map(|p| p[0]), Ok(0), "cancelled drop releases pending on cmd_c only");

        // Case 3: recorded lhs extended with plain rhs.
        let mut rec_lhs = deferred(&[cmd_a]);
        let plain_rhs: Batch = vec![0x2196_cafe].into();
        rec_lhs.extend(plain_rhs);
        assert_eq!(rec_lhs.recordings.len(), 2);
        assert_ne!(rec_lhs.recordings[0], (0, 0));
        assert_eq!(rec_lhs.recordings[1], (0, 0));
        drop(rec_lhs);

        discarded(&[cmd_a, cmd_b, cmd_c]);
    }
}
