//! Transient read allocations. The map, detiler and each queued request
//! share one Arc. Only its last drop can return the storage to this pool.
//! Reused bytes are initialized but private until storage replaces every
//! successful range (including the zero tail of a short read).

use std::alloc::{Layout, alloc_zeroed};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

const MIN: usize = 64 << 10;
const MAX: usize = 8 << 20;
const LARGE: usize = 256 << 10;
const LIMIT: usize = 64 << 20;
const IDLE: Duration = Duration::from_secs(10);

struct Options {
    pool: Option<Mutex<Pool>>,
    demand_zero: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();
static REUSES: AtomicU64 = AtomicU64::new(0);
static VIRTUAL: AtomicU64 = AtomicU64::new(0);
static HEAP: AtomicU64 = AtomicU64::new(0);

fn options() -> &'static Options {
    static POOL: OnceLock<bool> = OnceLock::new();
    static DEMAND: OnceLock<bool> = OnceLock::new();
    OPTIONS.get_or_init(|| Options {
        pool: crate::perf_flags::env_bool(&POOL, "JAXE_MIP_READ_POOL", "reuse mip read buffers")
            .then(|| {
                let small = jaxe_core::support::requested("ram")
                    && std::env::var_os("JAXE_MIP_READ_POOL").is_none()
                    && limited_ram(crate::host::physical_ram());
                Mutex::new(Pool::with_policy(crate::host::memory_headroom(), small))
            }),
        demand_zero: crate::perf_flags::env_bool(
            &DEMAND,
            "JAXE_MIP_DEMAND_ZERO",
            "demand-zero pages for large mip reads",
        ),
    })
}

struct Block {
    at: *mut u8,
    capacity: usize,
    virtual_pages: bool,
}

// SAFETY: owned storage with no thread-affine destructor. While registered,
// requests write disjoint ranges and detiling waits for complete coverage.
unsafe impl Send for Block {}
unsafe impl Sync for Block {}

impl Block {
    fn charge(&self) -> usize {
        // A private reservation commits whole pages on x64 Windows.
        if self.virtual_pages {
            self.capacity.next_multiple_of(4096)
        } else {
            self.capacity
        }
    }

    /// None where there is no memory left for it.
    fn new(capacity: usize, demand_zero: bool) -> Option<Self> {
        Self::allocate(capacity, demand_zero, Self::try_virtual)
    }

    fn try_virtual(capacity: usize) -> Option<Self> {
        // SAFETY: request a fresh private, writable reservation. Windows
        // supplies initialized zero pages on first access.
        let at = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                capacity,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        (!at.is_null()).then(|| Self {
            at: at.cast(),
            capacity,
            virtual_pages: true,
        })
    }

    fn allocate(
        capacity: usize,
        demand_zero: bool,
        reserve: impl FnOnce(usize) -> Option<Self>,
    ) -> Option<Self> {
        if demand_zero
            && capacity >= LARGE
            && let Some(pages) = reserve(capacity)
        {
            return Some(pages);
        }
        let layout = Layout::array::<u8>(capacity).ok()?;
        assert_ne!(capacity, 0);
        // SAFETY: the layout, a boxed slice's as `drop` takes it, is not empty.
        let at = unsafe { alloc_zeroed(layout) };
        (!at.is_null()).then(|| Self {
            at,
            capacity,
            virtual_pages: false,
        })
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the allocator and original allocation size travel with
        // the block across reuses. Only the final owner frees it.
        unsafe {
            if self.virtual_pages {
                VirtualFree(self.at.cast(), 0, MEM_RELEASE);
            } else {
                drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                    self.at,
                    self.capacity,
                )));
            }
        }
    }
}

struct Pool {
    bins: BTreeMap<usize, Vec<Block>>,
    bytes: usize,
    limit: usize,
    last_use: Instant,
    // Only selected low-RAM systems count pressure samples on the maintenance
    // worker. Active allocations are never taken out of their owners' hands.
    recovery: Option<Recovery>,
}

fn limited_ram(total: Option<u64>) -> bool {
    total.is_some_and(|n| n > 0 && n <= 16 << 30)
}

#[derive(Default)]
struct Recovery {
    low: u8,
    healthy: u8,
    paused: bool,
}

impl Recovery {
    fn sample(&mut self, free: Option<(u64, u64)>) {
        let Some((ram, commit)) = free else {
            self.low = 0;
            self.healthy = 0;
            return;
        };
        let spare = ram.min(commit);
        self.low = if spare < 3 << 30 {
            self.low.saturating_add(1)
        } else {
            0
        };
        self.healthy = if spare >= 4 << 30 {
            self.healthy.saturating_add(1)
        } else {
            0
        };
        if self.low >= 2 {
            self.paused = true;
        } else if self.healthy >= 3 {
            self.paused = false;
        }
    }
}

fn limit(free: Option<(u64, u64)>) -> usize {
    match free.map(|(ram, commit)| ram.min(commit)) {
        Some(n) if n >= 4 << 30 => LIMIT,
        Some(n) if n >= 2 << 30 => LIMIT / 4,
        _ => 0,
    }
}

impl Pool {
    #[cfg(test)]
    fn new(free: Option<(u64, u64)>) -> Self {
        Self::with_policy(free, false)
    }

    fn with_policy(free: Option<(u64, u64)>, small: bool) -> Self {
        if small {
            tracing::info!("support pack RAM: adaptive idle mip buffer release");
        }
        Self {
            recovery: small.then(Recovery::default),
            bins: BTreeMap::new(),
            bytes: 0,
            limit: limit(free),
            last_use: Instant::now(),
        }
    }

    fn take(&mut self, len: usize) -> Option<Block> {
        // Best fit without rounding fresh allocations up. Bound slack on
        // active reads, which do not count against the idle-byte limit.
        let (&size, bin) = self.bins.range_mut(len..=len + len / 8).next()?;
        let block = bin.pop()?;
        if bin.is_empty() {
            self.bins.remove(&size);
        }
        self.bytes -= block.charge();
        self.last_use = Instant::now();
        Some(block)
    }

    fn put(&mut self, block: Block) -> Result<(), Block> {
        let charge = block.charge();
        if charge > self.limit.saturating_sub(self.bytes) {
            return Err(block);
        }
        self.bytes += charge;
        self.bins.entry(block.capacity).or_default().push(block);
        Ok(())
    }

    fn trim(&mut self, free: Option<(u64, u64)>, now: Instant) -> BTreeMap<usize, Vec<Block>> {
        self.limit = limit(free);
        if let Some(state) = &mut self.recovery {
            state.sample(free);
            if state.paused {
                self.limit = 0;
            }
        }
        if self.bytes > self.limit || now.saturating_duration_since(self.last_use) >= IDLE {
            self.bytes = 0;
            self.last_use = now;
            return std::mem::take(&mut self.bins);
        }
        BTreeMap::new()
    }
}

pub(crate) fn pooling() -> bool {
    OPTIONS.get().is_some_and(|o| o.pool.is_some())
}

/// Evidence of executed paths for ordinary builds, outside the timed run.
pub(crate) fn report_allocations() {
    if let Some(o) = OPTIONS.get()
        && (o.demand_zero || o.pool.is_some())
    {
        tracing::info!(
            reused = REUSES.load(Relaxed),
            demand_zero = VIRTUAL.load(Relaxed),
            heap = HEAP.load(Relaxed),
            "mip read allocations"
        );
    }
}

/// Sample pressure with the frame statistics, never once per allocation.
pub(crate) fn maintain() {
    if let Some(lock) = OPTIONS.get().and_then(|o| o.pool.as_ref()) {
        let free = crate::host::memory_headroom();
        if let Ok(mut pool) = lock.try_lock() {
            let was_paused = pool.recovery.as_ref().is_some_and(|s| s.paused);
            let before = pool.bytes;
            let retired = pool.trim(free, Instant::now());
            let paused = pool.recovery.as_ref().is_some_and(|s| s.paused);
            let released = before - pool.bytes;
            drop(pool);
            drop(retired);
            if paused != was_paused {
                tracing::info!(paused, released, "support pack RAM: idle mip retention");
            }
        }
    }
}

pub(super) struct Memory {
    block: Option<Block>,
    pub(super) len: usize,
    pub(super) reused: bool,
}

impl Memory {
    /// None where there is no memory left for it.
    pub(super) fn for_read(len: usize) -> Option<Arc<Self>> {
        #[cfg(feature = "diagnostics")]
        let mut timing = crate::mip_trace::span(crate::mip_trace::Kind::Heap, len as u64);
        let opts = options();
        let spare = opts
            .pool
            .as_ref()
            .filter(|_| (MIN..=MAX).contains(&len))
            .and_then(|lock| lock.try_lock().ok()?.take(len));
        let reused = spare.is_some();
        let block = spare.or_else(|| {
            let demand_zero = opts.demand_zero && jaxe_shader::emit::rdna4::allow_mip_demand_zero();
            Block::new(len, demand_zero)
        })?;
        if opts.pool.is_some() || opts.demand_zero {
            let counter = if reused {
                &REUSES
            } else if block.virtual_pages {
                &VIRTUAL
            } else {
                &HEAP
            };
            counter.fetch_add(1, Relaxed);
        }
        #[cfg(feature = "diagnostics")]
        if let Some(timing) = &mut timing {
            use crate::mip_trace::Kind;
            timing.outcome(if reused {
                Kind::Reuse
            } else if block.virtual_pages {
                Kind::Virtual
            } else {
                Kind::Heap
            });
        }
        Some(Arc::new(Self {
            block: Some(block),
            len,
            reused,
        }))
    }

    pub(super) fn at(&self) -> *mut u8 {
        self.block.as_ref().expect("live mip buffer").at
    }

    /// # Safety
    /// All held ranges have been successfully filled and no writer remains.
    pub(super) unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: the caller checked coverage. Only the logical length is visible.
        unsafe { std::slice::from_raw_parts(self.at(), self.len) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        if let Some(lock) = &options().pool
            && (MIN..=MAX).contains(&self.len)
            && let Ok(mut pool) = lock.try_lock()
        {
            let refused = pool.put(self.block.take().expect("last mip buffer reference"));
            drop(pool);
            drop(refused);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Option<(u64, u64)> = Some((8 << 30, 8 << 30));

    #[test]
    fn demand_zero_threshold_and_allocation_failure_keep_initialized_storage() {
        for (len, enabled, fail, expect_virtual) in [
            (LARGE - 1, true, false, false),
            (LARGE, false, false, false),
            (LARGE, true, true, false),
            (LARGE, true, false, true),
        ] {
            let block = Block::allocate(len, enabled, |n| {
                if fail { None } else { Block::try_virtual(n) }
            })
            .unwrap();
            assert_eq!(block.virtual_pages, expect_virtual);
            if expect_virtual {
                assert_eq!(block.at as usize % 4096, 0);
            }
            // SAFETY: new exclusive storage of exactly len initialized bytes.
            let bytes = unsafe { std::slice::from_raw_parts_mut(block.at, len) };
            assert!(bytes.iter().all(|&b| b == 0));
            bytes[len - 1] = 9;
        }
    }

    #[test]
    fn large_mip_reads_are_zeroed_and_live_through_the_last_hold() {
        let len = LARGE + 1;
        let read = Arc::new(Memory {
            block: Block::new(len, true),
            len,
            reused: false,
        });
        let held = read.clone();
        drop(read);
        // SAFETY: the last hold owns the allocation and no worker is using it.
        unsafe {
            assert!(held.bytes().iter().all(|&b| b == 0));
            held.at().add(len - 1).write(17);
            assert_eq!(held.bytes()[len - 1], 17);
        }
    }

    #[test]
    fn reuse_selects_smallest_fit_and_accounts_for_real_capacity() {
        let mut pool = Pool::new(ROOM);
        for len in [LARGE, LARGE + 128] {
            assert!(pool.put(Block::new(len, true).unwrap()).is_ok());
        }
        assert!(pool.take(LARGE / 2).is_none());
        assert!(pool.take(LARGE + 129).is_none());
        let active = pool.take(LARGE - 1).unwrap();
        assert_eq!(active.capacity, LARGE);
        assert_eq!(pool.bytes, LARGE + 4096);
        // A live allocation survives a trim and cannot return under pressure.
        let retired = pool.trim(Some((8 << 30, 1 << 30)), Instant::now());
        assert_eq!(retired.len(), 1);
        assert_eq!(pool.bytes, 0);
        assert!(pool.put(active).is_err());
        assert!(pool.take(LARGE).is_none());
        assert!(pool.trim(ROOM, Instant::now()).is_empty());
        assert!(pool.put(Block::new(MIN, false).unwrap()).is_ok());
        drop(pool.trim(ROOM, pool.last_use + IDLE));
        assert_eq!(pool.bytes, 0);
    }

    #[test]
    fn support_ram_retires_only_idle_blocks_and_waits_for_stable_recovery() {
        for total in [None, Some(0), Some(32 << 30)] {
            assert!(!limited_ram(total));
        }
        for total in [8, 16] {
            assert!(limited_ram(Some(total << 30)));
        }
        let mut pool = Pool::with_policy(ROOM, true);
        let now = pool.last_use;
        assert!(pool.put(Block::new(MIN, false).unwrap()).is_ok());
        let held = pool.take(MIN).unwrap();
        assert!(pool.put(Block::new(MIN, false).unwrap()).is_ok());
        let low = Some((8 << 30, 2500 << 20));
        assert!(pool.trim(low, now).is_empty());
        assert_eq!(pool.bytes, MIN);
        assert!(!pool.trim(low, now).is_empty());
        assert_eq!(pool.bytes, 0);
        assert_eq!(pool.limit, 0);
        let held = pool.put(held).unwrap_err();
        for sample in [ROOM, None, ROOM, ROOM, Some((3 << 30, 8 << 30)), ROOM, ROOM] {
            drop(pool.trim(sample, now));
            assert_eq!(pool.limit, 0);
        }
        drop(pool.trim(ROOM, now));
        assert_eq!(pool.limit, LIMIT);
        assert!(pool.put(held).is_ok());
        let mut control = Pool::new(ROOM);
        for _ in 0..4 {
            drop(control.trim(low, now));
            assert_eq!(control.limit, LIMIT / 4);
        }
    }

    #[test]
    fn pool_rejects_excess_and_trims_on_ram_or_commit_pressure() {
        let mut pool = Pool::new(ROOM);
        assert_eq!(pool.limit, LIMIT);
        pool.limit = MIN;
        assert!(pool.put(Block::new(MIN, false).unwrap()).is_ok());
        assert!(pool.put(Block::new(MIN, false).unwrap()).is_err());
        assert_eq!(pool.bytes, MIN);
        assert_eq!(limit(Some((3 << 30, 8 << 30))), LIMIT / 4);
        assert_eq!(limit(Some((8 << 30, 3 << 30))), LIMIT / 4);
        assert_eq!(limit(None), 0);
        drop(pool.trim(Some((1 << 30, 8 << 30)), Instant::now()));
        assert_eq!(pool.limit, 0);
        assert_eq!(pool.bytes, 0);
    }
}
