//! `JAXE_OBJECT_DIRECT=1` (opt-in, default off; ported from `vb-engine` /
//! upstream #5707, after Nipeno's `RicerBoy/DropItLikeItsHot#289` design,
//! GPL-3.0-or-later; first-use reservation adapted from `ka1qux/clancy-bogdy`
//! `b7352bf0`): a buffer object's copy in CPU-mapped `GPU_UPLOAD` card memory
//! (`Shadow::uploaded_copy`), written in place at first use and write-lock
//! closes where that is as safe as the queued staging upload it replaces.
//!
//! Synchronization rule per buffer object (one stripe):
//! - `marks[0]` (`COPY`): newest submission whose take of `OWNED_SENDS` took a
//!   queued upload of this copy, or [`PENDING`] while one awaits a take. While
//!   `copy > finished`, a direct write could be overwritten by that older copy,
//!   so the upload falls back to the queued staging path.
//! - `marks[1]` (`DIRECT`): first submission that can see the newest direct
//!   write (`cut + 1` when decided). While `direct > finished && direct <= cut`,
//!   a submission in flight may still be reading those bytes, so the upload
//!   falls back to the queued staging path.
//! - Post-cut window (`CUT != EXECUTED`): after `Host::submit` cuts submission
//!   `N` and before `ExecuteCommandLists` hands `N` to the card, a write
//!   stamped `N + 1` could land ahead of `N`'s GPU reads; all direct writes
//!   fall back to queued staging copies while the window is open.
//!
//! Lock ordering (strictly acyclic):
//! `shadow::buffers_mut` -> `OWNED_SENDS` -> `Direct::lock`.
//! Neither `Direct::lock` nor `cut()` ever acquires `buffers_mut`, and
//! `cut()` waits for in-flight writes with `OWNED_SENDS` released.
//!
//! PCIe safety: the mapping is write-combined card memory. It is only ever
//! written (never read back over PCIe, even in diagnostics builds). After
//! stores complete, an x86-64 `SFENCE` (or `SeqCst` fence elsewhere) drains
//! the CPU's write-combining buffers before decrementing the active epoch
//! count and releasing `Direct::lock`.

use std::sync::atomic::{
    AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex, MutexGuard};

use super::{OWNED_SENDS, Shadow};

/// A copy's `COPY` mark while an upload of it waits in `OWNED_SENDS`.
const PENDING: u64 = u64::MAX;

/// Whether an in-place write is safe for an object whose marks are `copy` and
/// `direct`, with submissions up to `cut` cut and up to `finished` finished.
pub(super) fn may_write(copy: u64, direct: u64, finished: u64, cut: u64) -> bool {
    let copy_landed = copy <= finished;
    let seen_in_flight = direct > finished && direct <= cut;
    copy_landed && !seen_in_flight
}

/// Submission cut / execute window and two-slot parity epoch counter waiting
/// for in-flight write-combining stores to drain before `ExecuteCommandLists`.
struct Gate {
    cut: AtomicU64,
    executed: AtomicU64,
    epoch: AtomicU64,
    writing: [AtomicU64; 2],
}

impl Gate {
    const fn new() -> Self {
        Self {
            cut: AtomicU64::new(0),
            executed: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            writing: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    /// Whether a cut submission has not yet been handed to the card.
    fn post_cut(&self) -> bool {
        self.cut.load(Acquire) != self.executed.load(Acquire)
    }

    fn cut_now(&self) -> u64 {
        self.cut.load(Acquire)
    }

    /// Called under `OWNED_SENDS`: marks submission `number` as cut (opening
    /// the post-cut window) and returns the epoch whose writes the cut waits
    /// for once `OWNED_SENDS` is released.
    fn cut_locked(&self, number: u64) -> u64 {
        self.cut.fetch_max(number, Release);
        self.epoch.fetch_add(1, AcqRel)
    }

    /// Closes the post-cut window once submission `number` has been handed to
    /// the card.
    fn executed(&self, number: u64) {
        self.executed.fetch_max(number, Release);
    }

    /// Called under `OWNED_SENDS` when a direct write is reserved.
    fn enter(&self) -> u64 {
        let epoch = self.epoch.load(Relaxed);
        self.writing[(epoch & 1) as usize].fetch_add(1, Release);
        epoch
    }

    /// Drains CPU write-combining stores and marks the write of `epoch` done.
    fn done(&self, epoch: u64) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: `SFENCE` orders the CPU's own write-combining stores without
        // touching memory.
        unsafe {
            std::arch::x86_64::_mm_sfence();
        }
        #[cfg(not(target_arch = "x86_64"))]
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        self.writing[(epoch & 1) as usize].fetch_sub(1, Release);
    }

    /// Waits with no lock held until every direct write decided before `epoch`
    /// has drained its write-combining stores.
    fn wait_written(&self, epoch: u64) {
        let writing = &self.writing[(epoch & 1) as usize];
        for _ in 0..2_000 {
            if writing.load(Acquire) == 0 {
                return;
            }
            std::hint::spin_loop();
        }
        let mut yields = 0u32;
        while writing.load(Acquire) != 0 {
            if yields < 256 {
                yields += 1;
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

static GATE: Gate = Gate::new();

/// RAII guard ensuring `GATE.executed(number)` fires on every path past `cut()`,
/// closing the post-cut window even on early return.
pub(crate) struct CutGuard<'a> {
    gate: &'a Gate,
    number: u64,
    active: bool,
}

impl CutGuard<'_> {
    /// Marks this cut submission as handed to the card, closing the post-cut
    /// window immediately (idempotent; `Drop` is a backstop).
    pub(crate) fn fire(&mut self) {
        if self.active {
            self.active = false;
            self.gate.executed(self.number);
        }
    }
}

impl Drop for CutGuard<'_> {
    fn drop(&mut self) {
        self.fire();
    }
}

/// Cuts submission `number` after its last take of `OWNED_SENDS` and waits for
/// every direct write decided before it to drain to card memory. Zero-cost
/// no-op when `JAXE_OBJECT_DIRECT` is off.
pub(super) fn cut(number: u64) -> CutGuard<'static> {
    if !crate::bufobj::direct_wanted() {
        return CutGuard {
            gate: &GATE,
            number: 0,
            active: false,
        };
    }
    let epoch = {
        let _sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        GATE.cut_locked(number)
    };
    GATE.wait_written(epoch);
    CutGuard {
        gate: &GATE,
        number,
        active: true,
    }
}

/// Per-object state for a buffer object mapped in `GPU_UPLOAD` card memory.
pub(super) struct Direct {
    /// CPU write-combined pointer covering at least `shadow.len` bytes.
    map: usize,
    /// `[0]` = `COPY` mark (`PENDING` or submission number that took a queued
    /// upload); `[1]` = `DIRECT` mark (first submission that can see the newest
    /// in-place write).
    marks: [AtomicU64; 2],
    /// Serializes writes to this object (direct writes, queued fallback
    /// snapshots, and diagnostic guard checks). Always acquired after
    /// `OWNED_SENDS`, never before.
    lock: Mutex<()>,
}

impl Direct {
    pub(super) fn new(map: *mut u8) -> Direct {
        Direct {
            map: map as usize,
            marks: [AtomicU64::new(0), AtomicU64::new(0)],
            lock: Mutex::new(()),
        }
    }

    /// Called under `OWNED_SENDS`. A queued fallback takes this lock before
    /// reading title memory so it cannot pass an unfinished direct write.
    pub(super) fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn reserve(&self, finished: u64, cut: u64, post_cut: bool) -> Option<MutexGuard<'_, ()>> {
        if post_cut
            || !may_write(
                self.marks[0].load(Relaxed),
                self.marks[1].load(Relaxed),
                finished,
                cut,
            )
        {
            return None;
        }
        self.marks[1].fetch_max(cut + 1, Relaxed);
        Some(self.lock())
    }
}

/// Telemetry since the last frame line:
/// `[0..2]` = closes written in place (count, bytes);
/// `[2..4]` = closes queued instead because marks/post-cut disallowed (count, bytes);
/// `[4..6]` = first uses written in place (count, bytes).
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// An upload of `shadow` was queued into `OWNED_SENDS` (under `OWNED_SENDS`).
pub(super) fn queued(shadow: &Shadow) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(PENDING, Relaxed);
    }
}

/// Submission `number` took queued uploads, `shadow`'s among them (under
/// `OWNED_SENDS`).
pub(super) fn taken(shadow: &Shadow, number: u64) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(number, Relaxed);
    }
}

/// A reserved in-place write. `Drop` drains WC stores and decrements the epoch
/// count BEFORE releasing `_writing` (`Direct::lock`).
pub(super) struct Write<'a> {
    shadow: &'a Arc<Shadow>,
    object: &'a crate::bufobj::Object,
    direct: &'a Direct,
    why: crate::bufobj::Sent,
    _writing: MutexGuard<'a, ()>,
    epoch: u64,
}

/// Reserves an in-place write under `OWNED_SENDS`. Returns `None` when a queued
/// staging copy must handle the upload instead.
pub(super) fn begin(shadow: &Arc<Shadow>, why: crate::bufobj::Sent) -> Option<Write<'_>> {
    let direct = shadow.object_direct.as_deref()?;
    let object = shadow.uploaded.as_deref()?;
    let _sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    let (finished, cut) = (crate::host::finished(), GATE.cut_now());
    let Some(writing) = direct.reserve(finished, cut, GATE.post_cut()) else {
        if matches!(why, crate::bufobj::Sent::Close) {
            COUNTS[2].fetch_add(1, Relaxed);
            COUNTS[3].fetch_add(shadow.len, Relaxed);
        }
        return None;
    };
    let epoch = GATE.enter();
    Some(Write {
        shadow,
        object,
        direct,
        why,
        _writing: writing,
        epoch,
    })
}

impl Write<'_> {
    /// Copies title bytes straight into mapped card memory with no table or
    /// send lock held.
    pub(super) fn finish(self) {
        #[cfg(feature = "diagnostics")]
        check::written(self.shadow);
        // SAFETY: `direct.map` is non-null, mapped for at least `shadow.len`
        // bytes, held alive by `shadow`, and serialized by `_writing`.
        let into = unsafe {
            std::slice::from_raw_parts_mut(self.direct.map as *mut u8, self.shadow.len as usize)
        };
        super::write_object(self.object, self.why, into);
        match self.why {
            crate::bufobj::Sent::Close => {
                COUNTS[0].fetch_add(1, Relaxed);
                COUNTS[1].fetch_add(self.shadow.len, Relaxed);
            }
            crate::bufobj::Sent::First => {
                COUNTS[4].fetch_add(1, Relaxed);
                COUNTS[5].fetch_add(self.shadow.len, Relaxed);
            }
        }
    }
}

impl Drop for Write<'_> {
    fn drop(&mut self) {
        // Runs before `_writing` (`MutexGuard`) drops: WC stores drain before
        // the next writer or submission cut can observe completion.
        GATE.done(self.epoch);
    }
}

/// Diagnostics, `JAXE_OBJECT_DIRECT`: re-checks guard conditions of up to
/// `EACH` direct objects per submission without ever reading write-combined
/// card memory back over PCIe.
#[cfg(feature = "diagnostics")]
pub(crate) mod check {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, Weak};

    use super::Shadow;

    pub(crate) const EACH: usize = 16;

    static COPIES: Mutex<Vec<(usize, Weak<Shadow>)>> = Mutex::new(Vec::new());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

    pub(super) fn written(shadow: &Arc<Shadow>) {
        let at = Arc::as_ptr(shadow) as usize;
        let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
        if !copies.iter().any(|(a, w)| *a == at && w.strong_count() > 0) {
            copies.retain(|(_, w)| w.strong_count() > 0);
            copies.push((at, Arc::downgrade(shadow)));
        }
    }

    pub(crate) fn sweep() {
        let picked: Vec<Arc<Shadow>> = {
            let copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
            if copies.is_empty() {
                return;
            }
            let from = NEXT.fetch_add(EACH as u64, Relaxed) as usize;
            (0..EACH.min(copies.len()))
                .filter_map(|k| copies[(from + k) % copies.len()].1.upgrade())
                .collect()
        };
        let finished = crate::host::finished();
        for copy in picked {
            let (Some(object), Some(d)) = (&copy.uploaded, &copy.object_direct) else {
                continue;
            };
            let pending = d.marks[0].load(Relaxed) > finished;
            let _writing = d.lock.lock().unwrap_or_else(|e| e.into_inner());
            if object.lock_open() || !object.in_class() || pending {
                COUNTS[1].fetch_add(1, Relaxed);
                continue;
            }
            COUNTS[0].fetch_add(1, Relaxed);
        }
    }

    pub(super) fn line() {
        let [checked, passed] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
        if checked + passed > 0 {
            tracing::debug!(
                "buffer objects' copies written in place (JAXE_OBJECT_DIRECT): {checked} re-checked, \
                 {passed} passed over (a lock open, left the class or an upload pending); never read back over PCIe"
            );
        }
    }
}

/// Periodic telemetry line when `JAXE_OBJECT_DIRECT=1` is active.
pub(crate) fn line(frames: f64) {
    if !crate::bufobj::direct_wanted() {
        return;
    }
    #[cfg(feature = "diagnostics")]
    check::line();
    let c: [u64; 6] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let [packed, heaps, refused] = crate::copyheaps::gpu_upload_counts();
    let all_closes = c[0] + c[2];
    tracing::info!(
        "buffer objects direct (JAXE_OBJECT_DIRECT=1) per frame: first {:.1} ({:.2} MB), closes in place {:.1} ({:.2} MB), \
         queued fallback {:.1} ({:.2} MB); {:.1}% closes in place (packed {packed} in {heaps} 256 KiB heaps, {refused} refused)",
        c[4] as f64 / frames,
        c[5] as f64 / 1e6 / frames,
        c[0] as f64 / frames,
        c[1] as f64 / 1e6 / frames,
        c[2] as f64 / frames,
        c[3] as f64 / 1e6 / frames,
        if all_closes == 0 {
            0.0
        } else {
            100.0 * c[0] as f64 / all_closes as f64
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn may_write_respects_pending_copies_and_inflight_reads() {
        assert!(may_write(0, 0, 0, 0));
        assert!(may_write(5, 5, 5, 6));
        // Queued copy not yet landed or still pending.
        assert!(!may_write(PENDING, 0, 10, 10));
        assert!(!may_write(7, 0, 6, 7));
        assert!(may_write(7, 0, 7, 7));
        // Direct write already visible to an in-flight cut submission.
        assert!(!may_write(0, 8, 7, 8));
        assert!(!may_write(0, 8, 7, 9));
        // Direct write stamped for cut + 1 (not yet cut) can be overwritten.
        assert!(may_write(0, 9, 7, 8));
        // Once that submission finishes, direct writes are allowed again.
        assert!(may_write(0, 8, 8, 9));
    }

    #[test]
    fn mapped_first_write_serializes_closes_and_marks_the_next_cut() {
        let mut byte = 0u8;
        let direct = Direct::new(&raw mut byte);
        let first = direct
            .reserve(8, 10, false)
            .expect("the new mapping has no pending copies");
        assert_eq!(direct.marks[1].load(Relaxed), 11);
        assert!(direct.lock.try_lock().is_err());
        drop(first);
        // A later close before the cut can replace the same bytes. Once
        // the cut has seen them, the GPU must finish before the next one.
        assert!(direct.reserve(8, 10, false).is_some());
        assert!(direct.reserve(10, 11, false).is_none());
        assert!(direct.reserve(11, 11, false).is_some());
        assert_eq!(direct.marks[1].load(Relaxed), 12);
    }

    #[test]
    fn mapped_first_write_falls_back_across_a_cut_or_queued_copy() {
        let mut byte = 0u8;
        let direct = Direct::new(&raw mut byte);
        assert!(direct.reserve(4, 5, true).is_none());
        direct.marks[0].store(PENDING, Relaxed);
        assert!(direct.reserve(5, 5, false).is_none());
        direct.marks[0].store(6, Relaxed);
        assert!(direct.reserve(5, 6, false).is_none());
        assert_eq!(direct.marks[1].load(Relaxed), 0);
        assert!(direct.reserve(6, 6, false).is_some());
    }

    #[test]
    fn gate_post_cut_window_and_epoch_wait_coordinate_cleanly() {
        let gate = Gate::new();
        assert!(!gate.post_cut());
        let epoch = gate.enter();
        assert_eq!(epoch, 0);
        let cut_epoch = gate.cut_locked(1);
        assert_eq!(cut_epoch, 0);
        assert!(gate.post_cut());
        assert_eq!(gate.cut_now(), 1);
        // Background writer finishes the entered epoch so wait_written unblocks.
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::yield_now();
                gate.done(epoch);
            });
            gate.wait_written(cut_epoch);
        });
        let mut guard = CutGuard {
            gate: &gate,
            number: 1,
            active: true,
        };
        assert!(gate.post_cut());
        guard.fire();
        assert!(!gate.post_cut());
        // Idempotent second fire and drop.
        guard.fire();
        drop(guard);
        assert!(!gate.post_cut());

        // Backstop Drop closes post-cut even without explicit fire().
        let _ = gate.cut_locked(2);
        assert!(gate.post_cut());
        {
            let _backstop = CutGuard {
                gate: &gate,
                number: 2,
                active: true,
            };
            assert!(gate.post_cut());
        }
        assert!(!gate.post_cut());
    }
}
