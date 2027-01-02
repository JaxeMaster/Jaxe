//! A COPY timeline for new texture-event resources. No existing readers, mip
//! operations or in-place refreshes. Graphics waits immediately before it
//! submits the first COMMON -> shader-read transition for this batch.
use super::*;
use std::sync::atomic::AtomicU64;

struct Timeline {
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    last: AtomicU64,
}

static QUEUE: OnceLock<Option<Timeline>> = OnceLock::new();

/// Snapshot only. Never initialize a copy queue during shutdown.
pub(super) fn exit_fence() -> Option<(&'static ID3D12Fence, u64)> {
    let t = QUEUE.get()?.as_ref()?;
    Some((&t.fence, t.last.load(Ordering::Acquire)))
}

fn timeline() -> Option<&'static Timeline> {
    QUEUE
        .get_or_init(|| {
            if !jaxe_core::config::frame_feature("JAXE_TEXTURE_QUEUE") {
                return None;
            }
            let h = host()?;
            // SAFETY: independent copy queue and fence on the host device.
            unsafe {
                let queue = h
                    .device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COPY,
                        ..Default::default()
                    })
                    .ok()?;
                let fence = h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                Some(Timeline {
                    queue,
                    fence,
                    last: AtomicU64::new(0),
                })
            }
        })
        .as_ref()
}
pub(crate) fn enabled() -> bool {
    timeline().is_some()
}

pub(super) struct Batch {
    list: Option<Small>,
    copies: usize,
}

impl Batch {
    pub(super) fn new() -> Self {
        Self {
            list: None,
            copies: 0,
        }
    }
    pub(super) fn list(&mut self, host: &Host, count: usize) -> &ID3D12GraphicsCommandList {
        self.copies += count;
        &self
            .list
            .get_or_insert_with(|| {
                let kind = crate::allocators::COPY;
                let list = host
                    .closed_list(kind)
                    .unwrap_or_else(|| fail(format_args!("no list for texture copy")));
                let lease = crate::allocators::open(kind, &list)
                    .unwrap_or_else(|e| fail(format_args!("texture copy open: {e}")));
                (lease, list)
            })
            .1
    }
    pub(super) fn finish(
        self,
        host: &Host,
        bytes: u64,
        defer: bool,
    ) -> windows::core::Result<Option<(u64, Small)>> {
        let Some((lease, list)) = self.list else {
            return Ok(None);
        };
        let timeline = timeline().expect("texture created for the dedicated queue");
        // SAFETY: serialized by the host submission lock. The fresh destinations
        // were created COMMON and decay back to COMMON on this queue. The buffers,
        // textures and allocator stay live through the dependent graphics flight.
        unsafe {
            list.Close()?;
            lease.closed();
            crate::paging::execute(&timeline.queue, &[Some(list.cast()?)]);
            let value = timeline.last.fetch_add(1, Ordering::Relaxed) + 1;
            timeline.queue.Signal(&timeline.fence, value)?;
            crate::frame_lab::activated("queue");
            if crate::stream_work::budget() {
                BUDGET.lock().unwrap_or_else(|e| e.into_inner()).charge(
                    crate::frame::current(),
                    value,
                    bytes,
                );
            }
            if !defer {
                if crate::stream_work::copy_waits() {
                    host.flush_layer_lists();
                }
                if timeline.fence.GetCompletedValue() < value {
                    host.queues[crate::queues::GRAPHICS].Wait(&timeline.fence, value)?;
                }
            }
            if value == 1 || value % 1024 == 0 {
                tracing::info!(
                    batches = value,
                    subresources = self.copies,
                    bytes,
                    defer,
                    "dedicated texture copy"
                );
            }
            Ok(Some((value, (lease, list))))
        }
    }
}

pub(super) const FRAME_BYTES: u64 = 32 << 20;
const BUSY_BYTES: u64 = 64 << 20;

#[derive(Default)]
struct Budget {
    frame: u64,
    used: u64,
    busy: u64,
    flights: std::collections::VecDeque<(u64, u64)>,
}

impl Budget {
    fn fits(&mut self, frame: u64, completed: u64, bytes: u64) -> bool {
        while self.flights.front().is_some_and(|&(v, _)| v <= completed) {
            self.busy -= self.flights.pop_front().unwrap().1;
        }
        let used = if frame == self.frame { self.used } else { 0 };
        bytes <= FRAME_BYTES.saturating_sub(used) && bytes <= BUSY_BYTES.saturating_sub(self.busy)
    }

    // Mandatory work keeps its original queue and fence. Account it
    // against this frame only, never against the texture queue's fence.
    fn reserve(&mut self, frame: u64, bytes: u64) {
        if self.frame != frame {
            self.frame = frame;
            self.used = 0;
        }
        self.used = self.used.saturating_add(bytes).min(FRAME_BYTES);
    }

    fn charge(&mut self, frame: u64, fence: u64, bytes: u64) {
        if self.frame != frame {
            self.frame = frame;
            self.used = 0;
        }
        self.used += bytes;
        self.busy += bytes;
        self.flights.push_back((fence, bytes));
    }
}

static BUDGET: std::sync::LazyLock<Mutex<Budget>> = std::sync::LazyLock::new(Default::default);

// Host::submit serializes selection through signal. A refused batch stays
// on graphics, so exhausting the speculative COPY budget never drops work.
pub(super) fn admits(bytes: u64) -> bool {
    if !crate::stream_work::budget() || bytes == 0 {
        return true;
    }
    let Some(t) = timeline() else { return false };
    // SAFETY: the queue owns this monotonically increasing timeline.
    let completed = unsafe { t.fence.GetCompletedValue() };
    BUDGET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fits(crate::frame::current(), completed, bytes)
}

pub(super) fn shared_budget() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::stream_work::budget() && crate::perf_flags::automatic(&ON, "JAXE_COPY_SHARED_BUDGET")
}

pub(super) fn account(traffic: impl FnOnce() -> u64) {
    if shared_budget() {
        let bytes = traffic();
        if bytes != 0 {
            BUDGET.lock().unwrap_or_else(|e| e.into_inner()).reserve(crate::frame::current(), bytes);
        }
    }
}

#[test]
fn required_buffers_and_planned_readbacks_limit_only_this_frame() {
    let mut budget = Budget::default();
    budget.reserve(7, FRAME_BYTES - 1024);
    budget.reserve(7, 1000);
    assert!(budget.fits(7, 0, 24));
    assert!(!budget.fits(7, 0, 25));
    budget.reserve(7, u64::MAX);
    assert!(!budget.fits(7, 0, 1));
    assert!(budget.fits(8, 0, FRAME_BYTES));
    assert_eq!(budget.busy, 0);
}

struct Pending {
    fence: u64,
    frame: u64,
    lease: std::sync::Arc<Small>,
    resources: Vec<(std::sync::Arc<crate::texevents::Hosted>, ID3D12Resource)>,
}
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static HAS_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn park(fence: u64, lease: Small, drained: &crate::texevents::Drained) {
    let resources = drained
        .uploads
        .iter()
        .map(|u| {
            (
                u.hosted.clone(),
                u.buffer().expect("eligible upload retains its source"),
            )
        })
        .collect();
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    pending.push(Pending {
        fence,
        frame: crate::frame::current(),
        lease: std::sync::Arc::new(lease),
        resources,
    });
    HAS_PENDING.store(true, Ordering::Release);
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(fence, "first texture wait deferred"));
}

// Every subresource of a selected texture moves together. The original
// COPY fence and allocator are shared until the last graphics flight lands.
fn extract<T>(items: &mut Vec<T>, needed: impl Fn(&T) -> bool) -> Vec<T> {
    items.extract_if(.., |r| needed(r)).collect()
}

#[test]
fn mixed_upload_leaves_unread_textures_pending() {
    let mut ids = vec![2, 1, 2, 3];
    assert_eq!(extract(&mut ids, |v| *v == 2), [2, 2]);
    assert!(extract(&mut ids, |v| *v == 2).is_empty());
    assert_eq!(ids, [1, 3]);
    assert_eq!(extract(&mut ids, |_| true), [1, 3]);
    assert!(ids.is_empty());
}

fn due(reader: bool, intersects: bool, age: u64, depth: usize) -> bool {
    reader || intersects || age >= 2 || depth >= 32
}

pub(super) fn consumes(readers: Option<&[usize]>, texture: &ID3D12Resource) -> bool {
    readers.is_none_or(|ids| ids.contains(&(texture.as_raw() as usize)))
}

// The state transition is the first GPU consumer of the upload. Postpone
// both it and the wait across proven non-reading lists only. Bindless work
// with unknown coverage must conservatively consume every pending batch.
pub(super) fn resolve(
    host: &Host,
    number: u64,
    readers: Option<&[usize]>,
    ops: &[crate::mips::Op],
    drained: Option<&crate::texevents::Drained>,
) -> windows::core::Result<()> {
    use crate::mips::Op;
    use std::sync::Arc;
    if !HAS_PENDING.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if pending.is_empty() {
        return Ok(());
    }
    let frame = crate::frame::current();
    let mut required = Vec::new();
    let depth = pending.len();
    let reader =
        readers.is_none() || drained.is_some_and(|d| !d.mirrors.is_empty() || !d.unbind.is_empty());
    let mut i = 0;
    while i < pending.len() {
        let batch = &mut pending[i];
        if due(reader, false, frame.saturating_sub(batch.frame), depth) {
            required.push(pending.swap_remove(i));
            continue;
        }
        let selected = extract(&mut batch.resources, |(h, _)| {
            h.made().is_none_or(|r| consumes(readers, r))
                || ops.iter().any(|op| match op {
                    Op::Copy { from, into, .. } => Arc::ptr_eq(h, from) || Arc::ptr_eq(h, into),
                    Op::Upload { into, .. } => Arc::ptr_eq(h, into),
                    Op::Shows { hosted, .. } => Arc::ptr_eq(h, hosted),
                })
                || drained.is_some_and(|d| d.uploads.iter().any(|u| Arc::ptr_eq(h, &u.hosted)))
        });
        if !selected.is_empty() {
            required.push(Pending {
                fence: batch.fence,
                frame: batch.frame,
                lease: batch.lease.clone(),
                resources: selected,
            });
        }
        if batch.resources.is_empty() {
            pending.swap_remove(i);
        } else {
            i += 1;
        }
    }
    HAS_PENDING.store(!pending.is_empty(), Ordering::Release);
    drop(pending);
    let Some(value) = required.iter().map(|b| b.fence).max() else {
        return Ok(());
    };
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(value, reader, "first deferred texture transition"));
    let t = timeline().expect("pending COPY timeline");
    host.graphics_send(crate::queues::SEND_EVENT_TEXTURES, |_| false);
    let (lease, list) = host
        .small_list()
        .unwrap_or_else(|| fail(format_args!("texture transitions")));
    let mut barriers = Vec::new();
    let mut transitioned = FastSet::default();
    for b in &required {
        for (h, _) in &b.resources {
            if transitioned.insert(Arc::as_ptr(h) as usize) {
                barriers.push(transition(
                    h.made().expect("parked texture"),
                    D3D12_RESOURCE_STATE_COMMON,
                    crate::texevents::shader_read(),
                ));
            }
        }
    }
    // SAFETY: all fresh copies decay to COMMON. The retained batch keeps
    // both sides and the allocator alive through this graphics flight.
    unsafe {
        list.ResourceBarrier(&barriers);
        list.Close()?;
        host.flush_layer_lists();
        if t.fence.GetCompletedValue() < value {
            host.queues[crate::queues::GRAPHICS].Wait(&t.fence, value)?;
        }
        host.layer_execute(&[Some(list.cast()?)]);
    }
    keep_small(number, (lease, list), Vec::new());
    for b in &required {
        for (h, _) in &b.resources {
            h.set_sent(number);
        }
    }
    retire_vec(required);
    Ok(())
}

#[test]
fn budget_returns_bytes_only_when_the_recorded_fence_completes() {
    let mut budget = Budget::default();
    budget.charge(0, 3, FRAME_BYTES);
    assert!(!budget.fits(0, 0, 1));
    assert!(budget.fits(1, 0, FRAME_BYTES));
    budget.charge(1, 6, FRAME_BYTES);
    assert!(!budget.fits(2, 2, 1));
    assert!(budget.fits(2, 3, FRAME_BYTES));
    assert_eq!(budget.busy, FRAME_BYTES);
    assert!(budget.fits(2, 6, 1));
    assert_eq!(budget.busy, 0);
    assert!(!budget.fits(2, 6, u64::MAX));
}

#[test]
fn first_use_or_refresh_consumes_a_copy_but_empty_work_can_pass() {
    assert!(!due(false, false, 1, 1));
    assert!(due(true, false, 0, 1));
    assert!(due(false, true, 0, 1));
    assert!(due(false, false, 2, 1));
    assert!(due(false, false, 0, 32));
}

#[cfg(test)]
pub(super) fn exhaust_budget() {
    assert!(crate::stream_work::budget());
    let mut b = BUDGET.lock().unwrap();
    b.frame = crate::frame::current();
    b.used = FRAME_BYTES;
}
