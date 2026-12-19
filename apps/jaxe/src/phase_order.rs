//! Prefer long, ready work at a recording worker's existing dequeue point.
//! Adapted from ka1qux/clancy-larp (GPL-3.0-or-later, 43b986fd and
//! 3caa9354). We never hold start events, change submission order, or
//! increase thread priority. At most one displaced task can be running.
//! Always give the original head the next turn, even if the moved task
//! finishes before another worker wakes up.

use jaxe_game::hooks::{CallSite, PhaseQueue};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

const RING: usize = 128;
const HEAVY_US: u32 = 3_000;
const LOOKAHEAD: usize = 24;
static QUEUE: OnceLock<(PhaseQueue, usize, usize)> = OnceLock::new();
static ORDER: Order = Order::new();
static COST: [AtomicU64; 512] = [const { AtomicU64::new(0) }; 512];

struct Order {
    active: AtomicUsize,
    // Only the queue lock's owner changes this value.
    next_fifo: std::sync::atomic::AtomicBool,
}

impl Order {
    const fn new() -> Self {
        Self {
            active: AtomicUsize::new(0),
            next_fifo: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The caller holds the queue lock. The first entry after read is
    /// next. Zero ends a batch, and a missing cost means unready or untimed.
    fn choose(
        &self,
        ring: &mut [usize; RING],
        read: usize,
        count: usize,
        cost: impl Fn(usize) -> u32,
    ) {
        if self.next_fifo.swap(false, Ordering::Relaxed) || self.active.load(Ordering::Acquire) != 0
        {
            return;
        }
        let at = |i: usize| (read + 1 + i) % RING;
        let mut best = 0;
        let mut longest = HEAVY_US - 1;
        for i in 0..count.min(LOOKAHEAD) {
            let task = ring[at(i)];
            if task == 0 {
                break;
            }
            let us = cost(task);
            if us > longest {
                best = i;
                longest = us;
            }
        }
        if best == 0 {
            return;
        }
        let selected = ring[at(best)];
        for i in (1..=best).rev() {
            ring[at(i)] = ring[at(i - 1)];
        }
        ring[at(0)] = selected;
        self.next_fifo.store(true, Ordering::Relaxed);
        self.active.store(selected, Ordering::Release);
    }

    fn complete(&self, task: usize) {
        if task != 0 && self.active.load(Ordering::Relaxed) == task {
            let _ = self
                .active
                .compare_exchange(task, 0, Ordering::Release, Ordering::Relaxed);
        }
    }
}

// Store the exact (function RVA, phase id) beside the moving average.
// Collisions lose a timing sample but cannot give a different phase its cost.
#[derive(Clone, Copy)]
struct Phase(u64);
impl Phase {
    fn cost(self, slot: &AtomicU64) -> u32 {
        let value = slot.load(Ordering::Relaxed);
        if value >> 16 == self.0 {
            value as u16 as u32
        } else {
            0
        }
    }

    fn remember(self, slot: &AtomicU64, us: u32) {
        let old = self.cost(slot);
        let sample = us.min(50_000);
        let average = if old == 0 {
            sample
        } else {
            (7 * old + sample) / 8
        };
        slot.store(self.0 << 16 | u64::from(average), Ordering::Relaxed);
    }

    fn slot(self) -> &'static AtomicU64 {
        &COST[(self.0 as usize ^ (self.0 >> 20) as usize) % COST.len()]
    }
}

/// # Safety
/// The task, phase and optional semaphore are live under the queue lock
/// or owned by the worker before calling the original task runner.
unsafe fn ready(task: usize, base: usize, id_offset: usize) -> Option<Phase> {
    use std::sync::atomic::AtomicI32;
    if task == 0 {
        return None;
    }
    // SAFETY: the supported title build's task and phase layout, as above.
    unsafe {
        let phase = (task as *const usize).read();
        if phase == 0 {
            return None;
        }
        let wait = (phase as *const usize).read();
        if wait != 0 && (*(wait as *const AtomicI32)).load(Ordering::Acquire) >= 0 {
            return None;
        }
        let function = ((phase + 8) as *const usize).read().checked_sub(base)?;
        let id = ((phase + id_offset) as *const u32).read();
        Some(Phase(
            (u64::from(u32::try_from(function).ok()?) << 16) | u64::from(u16::try_from(id).ok()?),
        ))
    }
}

fn valid_ring(read: usize, write: usize, count: usize) -> bool {
    read < RING && write < RING && (2..=RING).contains(&count) && (read + count) % RING == write
}

extern "system" fn pop(lock: usize) -> usize {
    let &(q, base, id_offset) = QUEUE.get().expect("queue registered before recording");
    // SAFETY: same lock function and argument as the verified call site.
    let acquire: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + q.lock) };
    let result = acquire(lock);
    // SAFETY: the original lock is now held until the title releases it
    // after its pop. No queue reference escapes this critical section.
    unsafe {
        let load = |offset| ((base + offset) as *const u32).read_volatile() as usize;
        let (read, write, count) = (load(q.read_at), load(q.write_at), load(q.count_at));
        if valid_ring(read, write, count) {
            let ring = &mut *((base + q.ring) as *mut [usize; RING]);
            ORDER.choose(ring, read, count, |task| {
                ready(task, base, id_offset).map_or(0, |p| p.cost(p.slot()))
            });
        }
    }
    result
}

extern "system" fn run(task: usize, context: usize, async_context: usize) -> u64 {
    let &(q, base, id_offset) = QUEUE.get().expect("queue registered before recording");
    // SAFETY: the original task runner and the arguments passed to it.
    let original: extern "system" fn(usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(base + q.exec) };
    // SAFETY: sample only before the runner, which may free the phase.
    let phase = unsafe { ready(task, base, id_offset) };
    let start = Instant::now();
    let result = original(task, context, async_context);
    if let Some(p) = phase {
        p.remember(p.slot(), start.elapsed().as_micros().min(50_000) as u32);
    }
    ORDER.complete(task);
    result
}

pub fn install(hash: &str, base: usize) {
    if std::env::var("JAXE_SUBRENDER_ORDER").as_deref() != Ok("1") {
        return;
    }
    let Some(phases) = jaxe_game::hooks::hooks(hash).and_then(|h| h.render_phases) else {
        return;
    };
    let Some(q) = phases.queue else { return };
    // Check both first. If installing the second fails, the first only
    // times original calls and the recording order stays unchanged.
    let matches = |s: &CallSite| {
        // SAFETY: the table is for this exact image hash, mapped at base.
        unsafe { std::slice::from_raw_parts((base + s.rva) as *const u8, 5) == s.bytes }
    };
    if !matches(&q.exec_call) || !matches(&q.pop_lock) {
        tracing::warn!("render queue differs from the supported build, keeping original order");
        return;
    }
    if QUEUE.set((q, base, phases.id)).is_err() {
        return;
    }
    for (site, func) in [
        (q.exec_call, run as *const () as usize),
        (q.pop_lock, pop as *const () as usize),
    ] {
        // SAFETY: same ABI as each checked site, installed before the title runs.
        if let Err(e) = unsafe { jaxe_loader::call_site(base + site.rva, &site.bytes, func) } {
            tracing::warn!(%e, "render phase ordering unavailable");
            return;
        }
    }
    tracing::info!("recording workers prefer long ready phases with one promotion at a time");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_with_wraparound_and_batch_boundaries() {
        for read in 0..RING {
            let at = |i| (read + 1 + i) % RING;
            let order = Order::new();
            let mut ring = [0; RING];
            for (i, t) in [1, 2, 3, 4, 0, 5].into_iter().enumerate() {
                ring[at(i)] = t;
            }
            let weight = |t| [0, 500, 0, 5000, 5000, 9000][t];
            order.choose(&mut ring, read, 6, weight);
            assert_eq!(std::array::from_fn(|i| ring[at(i)]), [3, 1, 2, 4, 0, 5]);
            // The original front gets a turn, and another worker finishing
            // cannot free a slot while the long task is still running.
            order.choose(&mut ring, at(0), 5, weight);
            assert_eq!(ring[at(1)], 1);
            order.complete(1);
            order.choose(&mut ring, at(1), 4, weight);
            assert_eq!(ring[at(2)], 2);
            order.complete(3);
            order.choose(&mut ring, at(1), 4, weight);
            assert_eq!(ring[at(2)], 4);
        }
    }

    #[test]
    fn short_unready_and_untimed_tasks_never_jump_the_queue() {
        let mut ring = [0; RING];
        ring[1..6].copy_from_slice(&[1, 2, 3, 4, 5]);
        let order = Order::new();
        order.choose(&mut ring, 0, 5, |_| HEAVY_US - 1);
        assert_eq!(ring[1], 1);
        order.choose(&mut ring, 0, 5, |v| if v == 2 { HEAVY_US } else { 0 });
        order.complete(2);
        order.choose(&mut ring, 1, 4, |v| if v == 5 { 20_000 } else { 0 });
        assert_eq!(&ring[1..6], &[2, 1, 3, 4, 5]);
        assert!(valid_ring(127, 1, 2));
        for (r, w, n) in [
            (0, 2, 1),
            (0, 4, 3),
            (128, 2, 2),
            (0, 128, 128),
            (0, 1, 129),
        ] {
            assert!(!valid_ring(r, w, n));
        }
    }

    #[test]
    fn timings_do_not_cross_phase_ids_or_functions() {
        let slot = AtomicU64::new(0);
        let id = Phase(0xABCD_0102_0042);
        id.remember(&slot, 4000);
        id.remember(&slot, 8000);
        assert_eq!(id.cost(&slot), 4500);
        assert_eq!(Phase(id.0 + 1).cost(&slot), 0);
        assert_eq!(Phase(id.0 + 0x10000).cost(&slot), 0);
        id.remember(&slot, u32::MAX);
        assert_eq!(id.cost(&slot), 10187);
    }

    #[test]
    fn honors_readiness_and_build_metadata() {
        use std::sync::atomic::AtomicI32;
        let semaphore = AtomicI32::new(0);
        let base = 0x1000;
        let phase = [
            &semaphore as *const _ as usize,
            base + 0xabcd,
            0,
            42usize << 32,
        ];
        let task = phase.as_ptr() as usize;
        let ptr = &task as *const _ as usize;
        // SAFETY: local fixture is live for both reads.
        assert!(unsafe { ready(ptr, base, 0x1c) }.is_none());
        semaphore.store(-1, Ordering::Release);
        assert_eq!(unsafe { ready(ptr, base, 0x1c) }.unwrap().0, 0xabcd_002a);
        let h = jaxe_game::hooks::hooks(
            "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
        )
        .unwrap();
        let phases = h.render_phases.unwrap();
        assert_eq!(phases.id, 0x1c);
        let q = phases.queue.unwrap();
        for (site, target) in [(q.pop_lock, q.lock), (q.exec_call, q.exec)] {
            assert_eq!(site.bytes[0], 0xe8);
            let delta = i32::from_le_bytes(site.bytes[1..].try_into().unwrap());
            assert_eq!((site.rva + 5).wrapping_add_signed(delta as isize), target);
        }
    }
}
