//! Asynchronous paging for committed, read-only textures.
//! Adapted from ZonX 539c2dc and iPixzl/larp a0267cf (GPL-3.0-or-later).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

// Committed read-only textures can be created before paging completes.
// Submitted lists wait on the GPU. A descriptor rewritten in place may
// already be visible to an earlier list, so its writer waits on the CPU.
// Placed resources stay under their heap's existing residency policy.

struct PagingFence {
    fence: ID3D12Fence,
    value: u64,
}

/// Keep the resource alive until its fence signals. Record a wait only
/// once per queue, even across concurrent command list submissions.
struct Pending {
    resource: ID3D12Resource,
    fence: ID3D12Fence,
    value: u64,
    waited: Vec<usize>,
}

struct Paging {
    /// Fences whose last signal came, for the next enqueue (one fence per
    /// enqueue in flight: the paging queue need not signal them in order).
    free: Vec<PagingFence>,
    pending: Vec<Pending>,
}

// Jaxe owns one device for the lifetime of the process.
static DEVICE: OnceLock<Option<ID3D12Device3>> = OnceLock::new();
static PAGING: Mutex<Paging> = Mutex::new(Paging {
    free: Vec::new(),
    pending: Vec::new(),
});

/// Entries in [`Paging::pending`]: 0 lets [`gate`] and [`settle`] go by
/// without the lock.
static PENDING: AtomicU64 = AtomicU64::new(0);

/// Textures made resident asynchronously, enqueues refused, CPU waits in
/// [`settle`], queue waits put by [`gate`].
static ASYNC_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn paging() -> std::sync::MutexGuard<'static, Paging> {
    PAGING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A resource created with CREATE_NOT_RESIDENT must be enqueued before
/// publication. Older drivers keep the resident creation path.
pub(crate) fn texture_heap_flag(device: &ID3D12Device) -> D3D12_HEAP_FLAGS {
    let paging = DEVICE.get_or_init(|| {
        if std::env::var("JAXE_ASYNC_RESIDENT").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")) {
            return None;
        }
        device
            .cast::<ID3D12Device3>()
            .map_err(|err| {
                tracing::info!(%err, "ID3D12Device3 unavailable, using synchronous texture residency");
            })
            .ok()
    });
    if paging.is_some() {
        D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT
    } else {
        D3D12_HEAP_FLAG_NONE
    }
}

/// Hands `resource`, created not resident ([`texture_heap_flag`]), to the
/// paging queue. `false` where that was refused: the caller lets it go and
/// creates it resident, as before.
pub(crate) fn enqueue(device: &ID3D12Device, resource: &ID3D12Resource) -> bool {
    let Ok(pageable) = resource.cast::<ID3D12Pageable>() else {
        return false;
    };
    let Some(Some(paging_device)) = DEVICE.get() else {
        return false;
    };
    // Creation and enqueue can enter the driver. Keep them out of the lock
    // used by queue submission. The caller has yet to publish the texture.
    // Loading can create many textures between submissions. Recycle signalled
    // fences periodically even if no queue has reached gate() yet.
    let mut retired = Vec::new();
    let free = {
        let mut p = paging();
        if p.free.is_empty() && p.pending.len() >= 64 && p.pending.len() % 64 == 0 {
            prune(&mut p, &mut retired);
        }
        p.free.pop()
    };
    drop(retired);
    let mut f = match free {
        Some(f) => f,
        // SAFETY: a plain creation.
        None => match unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) } {
            Ok(fence) => PagingFence { fence, value: 0 },
            Err(_) => {
                ASYNC_COUNTS[1].fetch_add(1, Ordering::Relaxed);
                return false;
            }
        },
    };
    let value = f.value + 1;
    // SAFETY: a live pageable of the device and a fence of ours, used by
    // this enqueue alone; the paging queue signals `value` once it is resident.
    let asked = unsafe {
        paging_device.EnqueueMakeResident(
            D3D12_RESIDENCY_FLAG_NONE,
            &[Some(pageable)],
            &f.fence,
            value,
        )
    };
    let mut p = paging();
    if let Err(e) = asked {
        p.free.push(f);
        ASYNC_COUNTS[1].fetch_add(1, Ordering::Relaxed);
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(error = %e, "residency: EnqueueMakeResident refused; that texture made resident at its creation (said once)");
        }
        return false;
    }
    f.value = value;
    p.pending.push(Pending {
        resource: resource.clone(),
        fence: f.fence,
        value,
        waited: Vec::new(),
    });
    PENDING.store(p.pending.len() as u64, Ordering::Release);
    ASYNC_COUNTS[0].fetch_add(1, Ordering::Relaxed);
    true
}

/// Takes the entries whose fence came out of the table, their fences back
/// for the next enqueues.
fn prune(p: &mut Paging, retired: &mut Vec<ID3D12Resource>) {
    let mut i = 0;
    while i < p.pending.len() {
        // SAFETY: a plain query (`u64::MAX` once the device is removed).
        if unsafe { p.pending[i].fence.GetCompletedValue() } >= p.pending[i].value {
            let done = p.pending.swap_remove(i);
            retired.push(done.resource);
            p.free.push(PagingFence {
                fence: done.fence,
                value: done.value,
            });
        } else {
            i += 1;
        }
    }
    PENDING.store(p.pending.len() as u64, Ordering::Release);
}

/// Submit a host command list batch behind pending texture paging work.
///
/// # Safety
/// The lists must be closed, valid for this queue, and their resources
/// kept alive until the GPU completes the batch.
pub(crate) unsafe fn execute(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
    gate(queue);
    // SAFETY: the caller meets ExecuteCommandLists' requirements.
    unsafe { queue.ExecuteCommandLists(lists) };
}

fn gate(queue: &ID3D12CommandQueue) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut retired = Vec::new(); // Release COM references outside the paging lock.
    let key = queue.as_raw() as usize;
    let mut p = paging();
    prune(&mut p, &mut retired);
    let mut fallback = Vec::new();
    for e in &mut p.pending {
        if e.waited.contains(&key) {
            continue;
        }
        // SAFETY: our queue and a fence of ours.
        match unsafe { queue.Wait(&e.fence, e.value) } {
            Ok(()) => {
                e.waited.push(key);
                ASYNC_COUNTS[3].fetch_add(1, Ordering::Relaxed);
            }
            Err(err) => {
                // Never submit a reference to memory that is still being paged in.
                fallback.push((e.fence.clone(), e.value));
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Ordering::Relaxed) {
                    tracing::warn!(error = %err, "residency: a queue could not be told to wait for a texture's residency (said once)");
                }
            }
        }
    }
    drop(p);
    for (fence, value) in fallback {
        wait_for(&fence, value);
    }
}

/// Before a view of `resource` is written where a list already sent may
/// read it: waits (on this thread) until the resource is resident, if its
/// residency is still pending.
pub(crate) fn settle(resource: &ID3D12Resource) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut retired = Vec::new();
    let key = resource.as_raw() as usize;
    let wait = {
        let mut p = paging();
        prune(&mut p, &mut retired);
        p.pending
            .iter()
            .find(|e| e.resource.as_raw() as usize == key)
            .map(|e| (e.fence.clone(), e.value))
    };
    if let Some((fence, value)) = wait {
        ASYNC_COUNTS[2].fetch_add(1, Ordering::Relaxed);
        let _zone = jaxe_tracy::zone!("residency: a view waits for its texture");
        wait_for(&fence, value);
    }
}

// Only time an actual residency fence. A GPU queue wait is asynchronous and
// its submission time says nothing about the time it took to page a texture.
fn wait_for(fence: &ID3D12Fence, value: u64) {
    let start = crate::frame_trace::enabled().then(std::time::Instant::now);
    wait_for_residency(fence, value);
    if let Some(start) = start {
        crate::frame_trace::residency(start.elapsed());
    }
}

fn wait_for_residency(fence: &ID3D12Fence, value: u64) {
    if crate::cardmem::auto::enabled() && timed_wait(fence, value) {
        return;
    }
    // SAFETY: a null event waits synchronously. On failure, poll until
    // completion or device removal (GetCompletedValue returns u64::MAX).
    unsafe {
        if fence
            .SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default())
            .is_err()
        {
            while fence.GetCompletedValue() < value {
                std::thread::yield_now();
            }
        }
    }
}

/// Report one missed 50 ms deadline while still waiting for the same fence.
/// On an OS error fall back to the original synchronous path. A timeout never
/// grants permission to use a texture.
fn timed_wait(fence: &ID3D12Fence, value: u64) -> bool {
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::Owned;

    thread_local! {
        // SAFETY: a new auto-reset event, owned by this thread.
        static EVENT: Option<Owned<HANDLE>> = unsafe {
            CreateEventW(None, false, false, None).ok().map(|h| Owned::new(h))
        };
    }
    // SAFETY: the live paging fence remains referenced by this waiter. Recheck
    // it after every wakeup, including a late signal from a previous use.
    unsafe {
        if fence.GetCompletedValue() >= value {
            return true;
        }
        let Some(event) = EVENT.with(|e| e.as_deref().copied()) else {
            return false;
        };
        if fence.SetEventOnCompletion(value, event).is_err() {
            return false;
        }
        let mut timeout = 50;
        while fence.GetCompletedValue() < value {
            match WaitForSingleObject(event, timeout) {
                WAIT_OBJECT_0 => {}
                WAIT_TIMEOUT if timeout == 50 && fence.GetCompletedValue() < value => {
                    crate::cardmem::auto::paging_stall();
                    timeout = 1000;
                }
                WAIT_TIMEOUT => {}
                _ => return false,
            }
        }
        true
    }
}

/// Hold a real fence open through the timeout. A test budget simulates
/// pressure without exhausting physical VRAM. Run in its own process.
#[test]
#[ignore = "D3D12, JAXE_TEST_VRAM_GB=8 and automatic memory management"]
fn pending_fence_trims_only_empty_card_heaps_and_still_waits() {
    use crate::{cardmem, heaps, host, hostmem::Pool};
    use std::time::{Duration, Instant};

    let h = host::host().expect("D3D12");
    assert!(cardmem::auto::enabled());
    let place = |kind, pool, state| {
        heaps::buffer(&h.device, kind, pool, 65536, state, D3D12_RESOURCE_FLAG_NONE).unwrap()
    };
    let live = place(heaps::Kind::Card, Pool::Bind, D3D12_RESOURCE_STATE_COMMON);
    drop(place(heaps::Kind::CardTilesFixed, Pool::RayTracing, D3D12_RESOURCE_STATE_COMMON));
    drop(place(heaps::Kind::Upload, Pool::Upload, D3D12_RESOURCE_STATE_GENERIC_READ));
    let before = heaps::counts();
    assert!(before[3] >= 3);
    cardmem::ask(Some(257 << 20));
    std::thread::sleep(Duration::from_millis(60)); // expire the cached DXGI sample
    let f = cardmem::figures().unwrap();
    assert!(f.target() > 0 && f.used >= f.target());
    // SAFETY: the isolated test owns this fence. Simulate a residency
    // completion with a CPU signal instead of delaying actual driver work.
    let fence = unsafe { h.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    paging().pending.push(Pending {
        resource: live.clone(), fence: fence.clone(), value: 1, waited: Vec::new(),
    });
    PENDING.store(1, Ordering::Release);
    host::trim_empty_heaps_over_budget(1);
    assert_eq!(heaps::counts(), before);
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| settle(&live));
        let start = Instant::now();
        while cardmem::auto::level() == 0 && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(1));
            cardmem::auto::tick(1); // before the first periodic sample
        }
        let blocked = !waiter.is_finished();
        host::trim_empty_heaps_over_budget(1);
        // SAFETY: release the test waiter even if the policy failed to trigger.
        unsafe { fence.Signal(1).unwrap() };
        waiter.join().unwrap();
        assert!(blocked);
    });
    assert_eq!(cardmem::auto::level(), 1);
    assert_eq!(cardmem::texture_drop_for_band(3), 0);
    assert_eq!(heaps::counts()[3], before[3] - 1);
    assert!(!cardmem::auto::take_urgent_trim());

    // Another paging signal at the regular sweep must not keep the unused
    // upload heap alive indefinitely. The live resource must survive both.
    cardmem::auto::paging_stall();
    cardmem::auto::tick(1);
    // Past the longest an upload heap waits (`heaps::ram_spare_ms`).
    let due = cardmem::auto::trim_ms().max(host::now_ms() + 60_000);
    host::trim_empty_heaps_over_budget(due);
    assert_eq!(heaps::counts()[3], before[3] - 2, "regular sweep must still release idle uploads");
    assert!(!cardmem::auto::take_urgent_trim());
    settle(&live);
    assert_eq!(PENDING.load(Ordering::Acquire), 0);
}

/// For the host frame log: textures made resident asynchronously,
/// enqueues refused, views that waited, queue waits.
pub(crate) fn async_counts() -> [u64; 4] {
    ASYNC_COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}
