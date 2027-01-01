//! The title's view slots go back to its pool only when no list in flight
//! can name them, and their host slots keep what they showed until then.
//!
//! The title gives a view slot back with `desc_view_pool_free`, a lock-free
//! push onto a list that is last in, first out, with no frame count and no
//! fence: the slot freed last is the next one handed out.
//! Two of its paths free a slot
//! while frames in flight still pick it by the index in their data (a
//! material's parameter change, the mip record's release): lists recorded
//! before the free, and for the mip record's release lists of the frame
//! being recorded at the free, recorded after it, carry the index (the same
//! section). On the console that shows nothing: at most one frame is in
//! flight, and a slot handed out again names nothing until its texture's
//! reads are complete, then complete memory. Here the slot's next view is of
//! a host texture whose bytes are copied in at the next submission, and a
//! list sent before reads the texture's piece of the heap as it was left.
//!
//! So the push waits: [`defer`] (from the detour of `desc_view_pool_free`,
//! on the title's thread) queues the slot, and it is pushed ([`send`], and
//! at each later free) when [`FRAMES`] frames have begun since and every
//! submission started by then has finished. The frames counted are the
//! title's submit thread's (`crate::frame::current`: the frame-begin items it
//! has processed), not its render thread's, and a frame's lists are all
//! submitted once the submit thread begins the next frame. While the render
//! thread records frame M, the last frame whose lists can name the slot is
//! M, and the count is M-2 at least: the render thread waits for the present
//! before the last, no more.
//! Once it has recorded M, that last frame is M+1, which the update thread
//! builds then and whose draw data may name the slot, and the count is M-1
//! at least. Either way the count rises by three before every such list is
//! submitted. Until the
//! push no view can be written in the slot: the pool does not have it. The
//! layer's own state is as before: the detour tells it at the title's call
//! that the slot is freed (`crate::descriptor` `view_slot_freeing`,
//! `view_slot_freed`), and its record reads as no view from then
//! ([`defer`] clears the word the push will overwrite with the list's link;
//! no title code reads a freed slot's record).
//!
//! The same wait keeps the host slot: a slot freed while it showed a texture
//! of `crate::texevents`' registry keeps showing it while the slot waits here
//! (`crate::texevents::freed_held`), for the lists above, which may run up to
//! the push. Just before the push [`send`] ends that hold, and the host slot
//! is made from its record, null (`crate::texevents::slot_returning`): after
//! the push the pool may give the slot to a view on any thread at once, and
//! that view's making must find the hold over. So no record is ever written
//! in a slot whose hold stands, and one clock, this module's, ends both.
//!
//! The pool has no count of its own and `desc_view_pool_alloc` returns 0
//! from an empty list, untested by its callers. More than [`LIMIT`] slots
//! waiting is taken as a fault of this module's: the oldest are pushed
//! early, their holds ended first all the same, counted and said once.
//!
//! What the push calls is the title's function as it was, which is a
//! compare-and-exchange loop on the pool's globals and may run on any
//! thread.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicBool, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

/// Frames the submit thread must have begun since a free before its stamp
/// is taken (module comment).
const FRAMES: u64 = 3;

/// Slots waiting at most. The pool holds 327,680; a driven run frees up to
/// some 2,800 a frame.
const LIMIT: usize = 65_536;

// An ordinary burst of 2,800 slots fits in eleven polls. Do not retain
// extra ready descriptors in the absence of known memory headroom.
const BATCH: usize = 256;
const MAX_CARRY: usize = 3072;
const MIN_ROOM: u64 = 512 << 20;

struct Waiting {
    slot: u64,
    /// The frame of the free.
    frame: u64,
    /// The last submission started when [`FRAMES`] frames had begun since
    /// the free; 0 until then.
    stamp: u64,
}

struct Queue {
    entries: VecDeque<Waiting>,
    /// Length of the stamped prefix `entries[0..stamped]` whose entries all
    /// have `stamp != 0`; every entry at `stamped..` still has `stamp == 0`.
    /// Advancing this cursor avoids rescanning thousands of already-stamped
    /// entries on every `defer` / `send`.
    stamped: usize,
    /// The frame when a poll left ready slots in the stamped prefix.
    split_at: Option<u64>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            stamped: 0,
            split_at: None,
        }
    }

    fn push(&mut self, slot: u64, frame: u64) {
        self.entries.push_back(Waiting {
            slot,
            frame,
            stamp: 0,
        });
    }

    /// Stamp eligible entries starting at `self.stamped`, then drain the
    /// ready prefix. A limited poll leaves its tail in the original queue.
    fn take_ready(
        &mut self,
        frame: u64,
        started: u64,
        finished: u64,
        allow_early: bool,
    ) -> (Vec<u64>, u64, u64) {
        if self.entries.is_empty() {
            return (Vec::new(), 0, 0);
        }
        // Oldest first, so the frames and the stamps rise along the queue.
        let stamp_value = started.max(1);
        while let Some(w) = self.entries.get_mut(self.stamped) {
            if frame < w.frame.saturating_add(FRAMES) {
                break;
            }
            w.stamp = stamp_value;
            self.stamped += 1;
        }
        let budget =
            if self.stamped > BATCH && !allow_early && crate::native_trials::options().slots {
                self.return_limit(frame, crate::cardmem::room().1)
            } else {
                usize::MAX
            };
        self.drain_ready(frame, finished, allow_early, budget)
    }

    // Only spread a burst within this frame. Only already-eligible slots
    // are delayed, and a queue under pressure keeps the original drain.
    fn return_limit(&self, frame: u64, room: Option<u64>) -> usize {
        if self.split_at.is_some_and(|earlier| earlier != frame)
            || self.entries.len() >= LIMIT / 4
            || room.is_none_or(|bytes| bytes < MIN_ROOM)
        {
            return usize::MAX;
        }
        // Some of the stamped prefix may still be in flight. Counting it
        // too can only reduce the number of eligible slots held back.
        BATCH.max(self.stamped.saturating_sub(MAX_CARRY))
    }

    fn drain_ready(
        &mut self,
        frame: u64,
        finished: u64,
        allow_early: bool,
        budget: usize,
    ) -> (Vec<u64>, u64, u64) {
        self.split_at = None;
        let mut ready = Vec::new();
        let mut early = 0u64;
        let mut waited_frames = 0u64;
        while let Some(w) = self.entries.front() {
            let over = allow_early && self.entries.len() > LIMIT;
            if !over && (w.stamp == 0 || finished < w.stamp) {
                break;
            }
            if ready.len() == budget {
                // Check eligibility before counting a split. The next
                // poll must see these same entries and their original fences.
                self.split_at = Some(frame);
                SPLITS.fetch_add(1, Relaxed);
                break;
            }
            let was_stamped = w.stamp != 0;
            early += u64::from(over && (!was_stamped || finished < w.stamp));
            waited_frames += frame.saturating_sub(w.frame);
            ready.push(w.slot);
            self.entries.pop_front();
            if was_stamped {
                self.stamped -= 1;
            }
        }
        (ready, early, waited_frames)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
/// Lock-free mirror of `!QUEUE.entries.is_empty()` so [`send`] skips locking
/// `QUEUE` when idle.
static HAS_WAITING: AtomicBool = AtomicBool::new(false);

/// `desc_view_pool_free` as it was (`apps/jaxe` `hooks`), as an address;
/// 0 until the detour is placed.
static PUSH: AtomicUsize = AtomicUsize::new(0);

const DEFERRED: usize = 0;
const PUSHED: usize = 1;
const EARLY: usize = 2;
const WAITED_FRAMES: usize = 3;
/// Host slots made null while their slot waits here: of texture and other
/// views (must be 0: `crate::texevents::freed_held` keeps a registry
/// texture's), of buffer views (the draws' pass over the buffer views picked
/// by index, `crate::draw`, looks at a freed one again and makes it null).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
const NULLED_WAITING: usize = 4;
const COUNTS: usize = 6;
static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static MOST: AtomicU64 = AtomicU64::new(0);
static EARLY_SAID: AtomicU64 = AtomicU64::new(0);
/// Diagnostics: the slots in [`QUEUE`], by their record's address, for
/// [`nulled`].
static WAITING: Mutex<Option<std::collections::HashSet<u64>>> = Mutex::new(None);

/// Diagnostics: whether the slot at `slot` (its record's address) waits
/// here for its push.
pub(crate) fn active() -> bool {
    PUSH.load(Relaxed) != 0
}

pub(crate) fn waits(slot: u64) -> bool {
    WAITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|w| w.contains(&slot))
}

/// The detour is placed: `push` is `desc_view_pool_free` as it was.
pub fn placed(push: usize) {
    PUSH.store(push, Relaxed);
}

/// The title freed the view slot at `slot` (its record's address), and the
/// layer has been told: the record reads as no view from here on, and the
/// slot goes back to the title's pool when no list in flight can name it
/// (module comment). The slots that can go back now do.
pub fn defer(slot: u64) {
    // A write of the record, counted as the layer's writes are
    // (`crate::descriptor::writing`).
    {
        let _writing = crate::descriptor::writing(slot);
        if cfg!(feature = "diagnostics") || jaxe_shader::emit::host_is_amd_vendor() {
            WAITING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(Default::default)
                .insert(slot);
        }
        // SAFETY: the slot's record, which the title gave up with this call
        // and which no thread writes until the pool hands the slot out
        // again; the push writes this word.
        unsafe { (slot as *mut u32).write_unaligned(0) };
    }
    FRAME[DEFERRED].fetch_add(1, Relaxed);

    let push = PUSH.load(Relaxed);
    let (ready, early, waited_frames) = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let frame = crate::frame::current();
        q.push(slot, frame);
        MOST.fetch_max(q.entries.len() as u64, Relaxed);
        let out = if push != 0 {
            let (started, finished) = (crate::host::started(), crate::host::finished());
            q.take_ready(
                frame,
                started,
                finished,
                !jaxe_shader::emit::host_is_amd_vendor(),
            )
        } else {
            (Vec::new(), 0, 0)
        };
        HAS_WAITING.store(!q.entries.is_empty(), Release);
        out
    };
    if push != 0 {
        finish_send(push, ready, early, waited_frames, &FREE_RETURNS);
    }
}

/// Pushes the slots whose wait is over (module comment), each after the
/// layer's hold on its host slot is ended; from [`defer`] and once a
/// submission (`Host::submit`). The holds are ended outside the queue's
/// lock: ending one takes the registry's lock and makes the host slot.
pub(crate) fn send() {
    let push = PUSH.load(Relaxed);
    if push == 0 || !HAS_WAITING.load(Acquire) {
        return;
    }
    let (ready, early, waited_frames) = {
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.entries.is_empty() {
            HAS_WAITING.store(false, Release);
            return;
        }
        let frame = crate::frame::current();
        let (started, finished) = (crate::host::started(), crate::host::finished());
        let out = q.take_ready(
            frame,
            started,
            finished,
            !jaxe_shader::emit::host_is_amd_vendor(),
        );
        if q.entries.is_empty() {
            HAS_WAITING.store(false, Release);
        }
        out
    };
    finish_send(push, ready, early, waited_frames, &SUBMIT_RETURNS);
}

struct Returns {
    batches: AtomicU64,
    count: AtomicU64,
    micros: AtomicU64,
    largest: AtomicU64,
    slowest: AtomicU64,
}

static SPLITS: AtomicU64 = AtomicU64::new(0);
static FREE_RETURNS: Returns = Returns::new();
static SUBMIT_RETURNS: Returns = Returns::new();

impl Returns {
    const fn new() -> Self {
        Self {
            batches: AtomicU64::new(0),
            count: AtomicU64::new(0),
            micros: AtomicU64::new(0),
            largest: AtomicU64::new(0),
            slowest: AtomicU64::new(0),
        }
    }

    fn record(&self, n: u64, us: u64) {
        self.batches.fetch_add(1, Relaxed);
        self.count.fetch_add(n, Relaxed);
        self.micros.fetch_add(us, Relaxed);
        self.largest.fetch_max(n, Relaxed);
        self.slowest.fetch_max(us, Relaxed);
    }
}

pub(crate) fn report() {
    for (caller, stats) in [("submit", &SUBMIT_RETURNS), ("free", &FREE_RETURNS)] {
        tracing::info!(
            caller,
            batches = stats.batches.load(Relaxed),
            returned = stats.count.load(Relaxed),
            return_us = stats.micros.load(Relaxed),
            peak_slots = stats.largest.swap(0, Relaxed),
            peak_us = stats.slowest.swap(0, Relaxed),
            splits = SPLITS.load(Relaxed),
            early = FRAME[EARLY].load(Relaxed),
            "view slot returns"
        );
    }
}

fn finish_send(push: usize, ready: Vec<u64>, early: u64, waited_frames: u64, stats: &Returns) {
    if waited_frames > 0 {
        FRAME[WAITED_FRAMES].fetch_add(waited_frames, Relaxed);
    }
    if early > 0 {
        FRAME[EARLY].fetch_add(early, Relaxed);
        if EARLY_SAID.swap(1, Relaxed) == 0 {
            tracing::warn!(
                "freed view slots: more than {LIMIT} wait to go back to the title's pool; the oldest go back before \
                 their lists have finished (said once; counted in the periodic line)"
            );
        }
    }
    if ready.is_empty() {
        return;
    }
    let n = ready.len() as u64;
    let started = (crate::native_trials::profile() || crate::native_trials::options().slots)
        .then(std::time::Instant::now);
    FRAME[PUSHED].fetch_add(n, Relaxed);
    if let Some(w) = WAITING.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        for &slot in &ready {
            w.remove(&slot);
        }
    }
    // SAFETY: `desc_view_pool_free(slot)` as it was, for a slot the title
    // freed and nothing has taken since; a compare-and-exchange loop on the
    // pool's list, on any thread.
    let push: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(push) };
    for slot in ready {
        // Before the push: once the pool has the slot, a view written there
        // on another thread is made at once and must find no hold.
        crate::descriptor::view_slot_returning(slot);
        push(slot);
    }
    if let Some(at) = started {
        stats.record(n, at.elapsed().as_micros() as u64);
    }
}

/// Diagnostics: the host slot of the title slot at `handle` was made null;
/// `buffer`: it held a buffer view. Counted if the slot waits here; of
/// texture and other views, counted by `what` it showed (the texture's
/// description) for the periodic line, and the first [`SAID`] since the
/// start or the title's last frame reset ([`frame_reset`]) said with `how`
/// (who made it null). What it showed, if it was so counted.
#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
pub(crate) fn nulled(
    handle: u64,
    buffer: bool,
    what: impl FnOnce() -> String,
    how: impl FnOnce() -> String,
) -> Option<String> {
    #[cfg(feature = "diagnostics")]
    if PUSH.load(Relaxed) != 0
        && WAITING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|w| w.contains(&handle))
    {
        FRAME[NULLED_WAITING + usize::from(buffer)].fetch_add(1, Relaxed);
        if !buffer {
            let what = what();
            if NULLED_SAID.fetch_add(1, Relaxed) < SAID {
                tracing::trace!(
                    "freed view slots: the host slot of {handle:#x} made null while the slot is held back: it showed \
                     {what}; {} (frame {})",
                    how(),
                    crate::frame::current()
                );
            }
            *NULLED_BY
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_with(Default::default)
                .entry(what.clone())
                .or_insert(0) += 1;
            return Some(what);
        }
    }
    None
}

/// The title's frame reset begins (`crate::dlss::resetting`): diagnostics
/// builds say the next [`SAID`] nulls of [`nulled`] again, those of what the
/// reset releases.
pub(crate) fn frame_reset() {
    #[cfg(feature = "diagnostics")]
    {
        NULLED_SAID.store(0, Relaxed);
        tracing::debug!(
            "freed view slots: the title's frame reset begins (frame {})",
            crate::frame::current()
        );
    }
}

/// The nulls [`nulled`] says at most, from the start and from each frame
/// reset.
#[cfg(feature = "diagnostics")]
const SAID: u64 = 200;
#[cfg(feature = "diagnostics")]
static NULLED_SAID: AtomicU64 = AtomicU64::new(0);
/// Since the last line: the nulls [`nulled`] counted of texture and other
/// views, by what the slot showed.
#[cfg(feature = "diagnostics")]
static NULLED_BY: Mutex<Option<std::collections::HashMap<String, u64>>> = Mutex::new(None);

/// The periodic line (diagnostics builds): per frame, the frees held back
/// and the slots pushed, how long they waited, those pushed early for the
/// limit (must be 0), and the host slots made null while they waited
/// ([`nulled`]), then those of texture and other views by what they showed.
pub(crate) fn line(frames: f64) {
    #[cfg(feature = "diagnostics")]
    {
        let c: [f64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed) as f64);
        let waiting = QUEUE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .len();
        if c[DEFERRED] > 0.0 || waiting > 0 {
            tracing::debug!(
                "freed view slots per frame: {:.1} held back from the title's pool, {:.1} given back (after {:.1} frames \
                 on average), {:.2} given back early for the limit of {LIMIT} waiting (expected 0); host slots made \
                 null while their slot was held back: of texture and other views {:.2} (expected 0), of buffer views \
                 {:.2}; now {waiting} wait, the most since the start {}",
                c[DEFERRED] / frames,
                c[PUSHED] / frames,
                if c[PUSHED] > 0.0 {
                    c[WAITED_FRAMES] / c[PUSHED]
                } else {
                    0.0
                },
                c[EARLY] / frames,
                c[NULLED_WAITING] / frames,
                c[NULLED_WAITING + 1] / frames,
                MOST.load(Relaxed),
            );
        }
        let by = NULLED_BY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_default();
        if !by.is_empty() {
            let mut by: Vec<(String, u64)> = by.into_iter().collect();
            by.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let kinds = by.len();
            let most: Vec<String> = by
                .iter()
                .take(16)
                .map(|(what, n)| format!("{n} of {what}"))
                .collect();
            tracing::debug!(
                "freed view slots: host slots of texture and other views made null while held back since the last \
                 line, by what they showed ({kinds} kinds, the 16 most): {}",
                most.join("; ")
            );
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = frames;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliced_returns_catch_up_after_a_frame_and_keep_inflight_stamps() {
        let mut q = Queue::new();
        for n in 0..600 {
            q.push(n, 1);
        }
        assert!(q.take_ready(4, 17, 16, false).0.is_empty());
        q.push(600, 4);
        assert!(q.take_ready(7, 42, 16, false).0.is_empty());
        let limit = q.return_limit(7, Some(MIN_ROOM));
        let (first, early, waited) = q.drain_ready(7, 17, false, limit);
        assert_eq!(first, (0..256).collect::<Vec<_>>());
        assert_eq!((early, waited), (0, 256 * 6));
        assert_eq!(q.split_at, Some(7));
        assert_eq!(q.stamped, 345);
        assert_eq!(q.return_limit(7, Some(MIN_ROOM)), 256);
        let next = q.return_limit(8, Some(MIN_ROOM));
        assert_eq!(next, usize::MAX);
        assert_eq!(
            q.drain_ready(8, 41, false, next).0,
            (256..600).collect::<Vec<_>>()
        );
        assert_eq!(q.split_at, None);
        assert_eq!(q.entries.front().unwrap().stamp, 42);
        assert_eq!(q.take_ready(8, 80, 42, false).0, [600]);
        assert!(q.entries.is_empty());
    }

    #[test]
    fn sliced_returns_keep_the_carry_bounded_and_bypass_pressure() {
        let mut q = Queue::new();
        for i in 0..5000 {
            q.push(i, 2);
        }
        assert!(q.take_ready(5, 27, 16, false).0.is_empty());
        assert_eq!(q.return_limit(5, None), usize::MAX);
        assert_eq!(q.return_limit(5, Some(MIN_ROOM - 1)), usize::MAX);
        let limit = q.return_limit(5, Some(MIN_ROOM));
        assert_eq!(q.drain_ready(5, 27, false, limit).0.len(), 5000 - MAX_CARRY);
        assert_eq!(q.entries.len(), MAX_CARRY);
        while q.entries.len() < LIMIT / 4 {
            q.push(5001, 5);
        }
        let limit = q.return_limit(5, Some(MIN_ROOM));
        assert_eq!(limit, usize::MAX);
        assert_eq!(q.drain_ready(5, 27, false, limit).0.len(), MAX_CARRY);
        assert_eq!(q.stamped, 0);
        assert_eq!(q.split_at, None);
        assert!(q.take_ready(6, 28, 27, false).0.is_empty());
    }

    fn ref_take_ready(
        q: &mut VecDeque<Waiting>,
        frame: u64,
        started: u64,
        finished: u64,
    ) -> (Vec<u64>, u64, u64) {
        if q.is_empty() {
            return (Vec::new(), 0, 0);
        }
        for w in q.iter_mut() {
            if w.stamp != 0 {
                continue;
            }
            if frame < w.frame.saturating_add(FRAMES) {
                break;
            }
            w.stamp = started.max(1);
        }
        let mut ready = Vec::new();
        let mut early = 0u64;
        let mut waited_frames = 0u64;
        while let Some(w) = q.front() {
            let over = q.len() > LIMIT;
            if !over && (w.stamp == 0 || finished < w.stamp) {
                break;
            }
            early += u64::from(over && (w.stamp == 0 || finished < w.stamp));
            waited_frames += frame.saturating_sub(w.frame);
            ready.push(w.slot);
            q.pop_front();
        }
        (ready, early, waited_frames)
    }

    #[test]
    fn queue_stamp_cursor_matches_full_scan_and_limit_eviction() {
        let mut fast = Queue::new();
        let mut reference: VecDeque<Waiting> = VecDeque::new();
        let mut slot = 0x1000u64;
        let mut frame = 1u64;
        let mut started = 1u64;
        let mut finished = 0u64;

        let check_invariant = |q: &Queue, r: &VecDeque<Waiting>| {
            assert_eq!(q.entries.len(), r.len());
            assert!(q.stamped <= q.entries.len());
            for (i, (a, b)) in q.entries.iter().zip(r.iter()).enumerate() {
                assert_eq!((a.slot, a.frame, a.stamp), (b.slot, b.frame, b.stamp));
                if i < q.stamped {
                    assert_ne!(a.stamp, 0, "prefix index {i} must be stamped");
                } else {
                    assert_eq!(a.stamp, 0, "suffix index {i} must be unstamped");
                }
            }
        };

        // Steady-state frames with staggered submissions & finishes.
        for step in 0..400u64 {
            if step % 20 == 0 {
                frame += 1;
            }
            if step % 7 == 0 {
                started += 1;
            }
            if step % 11 == 0 && finished < started {
                finished += 1;
            }
            for _ in 0..5 {
                slot += 0x20;
                fast.push(slot, frame);
                reference.push_back(Waiting {
                    slot,
                    frame,
                    stamp: 0,
                });
                let got = fast.take_ready(frame, started, finished, true);
                let exp = ref_take_ready(&mut reference, frame, started, finished);
                assert_eq!(got, exp);
                check_invariant(&fast, &reference);
            }
        }

        // Drain everything.
        frame += FRAMES + 1;
        started += 1;
        finished = started;
        let got = fast.take_ready(frame, started, finished, true);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got, exp);
        assert!(fast.entries.is_empty());
        assert_eq!(fast.stamped, 0);

        // Exceed LIMIT while stamped == 0 (all unstamped -> early eviction must not underflow stamped).
        for _ in 0..=LIMIT + 10 {
            slot += 0x20;
            fast.push(slot, frame);
            reference.push_back(Waiting {
                slot,
                frame,
                stamp: 0,
            });
        }
        assert!(
            fast.take_ready(frame, started, finished, false)
                .0
                .is_empty()
        );
        assert_eq!(fast.entries.len(), LIMIT + 11);
        let got = fast.take_ready(frame, started, finished, true);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got, exp);
        assert_eq!(got.1, 11);
        assert_eq!(fast.stamped, 0);
        check_invariant(&fast, &reference);

        // Exceed LIMIT with a mix of stamped (unfinished) and unstamped entries.
        frame += FRAMES;
        started += 10;
        let got = fast.take_ready(frame, started, finished, true);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got, exp);
        assert_eq!(fast.stamped, LIMIT);
        for _ in 0..5 {
            slot += 0x20;
            fast.push(slot, frame);
            reference.push_back(Waiting {
                slot,
                frame,
                stamp: 0,
            });
        }
        let got = fast.take_ready(frame, started, finished, true);
        let exp = ref_take_ready(&mut reference, frame, started, finished);
        assert_eq!(got, exp);
        assert_eq!(got.1, 5);
        assert_eq!(fast.stamped, LIMIT - 5);
        check_invariant(&fast, &reference);
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_slotfree_cursor_vs_full_scan() {
        use std::time::Instant;

        // Driven run: ~2,800 frees/frame x 3+ frames queued (~8,400 entries, first 2,800 stamped waiting on GPU finish).
        let mut fast = Queue::new();
        let mut old: VecDeque<Waiting> = VecDeque::new();
        for f in 1..=4u64 {
            for i in 0..2_800u64 {
                let s = (f << 20) + i * 32;
                fast.push(s, f);
                old.push_back(Waiting {
                    slot: s,
                    frame: f,
                    stamp: 0,
                });
            }
        }
        // Frame 4: frame-1 entries get stamped with stamp=10 (still in flight, finished=9).
        let _ = fast.take_ready(4, 10, 9, true);
        let _ = ref_take_ready(&mut old, 4, 10, 9);

        let defers = 2_800u64;
        let t0 = Instant::now();
        for i in 0..defers {
            let s = (5u64 << 20) + i * 32;
            old.push_back(Waiting {
                slot: s,
                frame: 4,
                stamp: 0,
            });
            let (ready, _, _) = ref_take_ready(&mut old, 4, 10, 9);
            std::hint::black_box(ready);
        }
        let old_dt = t0.elapsed();

        let t1 = Instant::now();
        for i in 0..defers {
            let s = (5u64 << 20) + i * 32;
            fast.push(s, 4);
            let (ready, _, _) = fast.take_ready(4, 10, 9, true);
            std::hint::black_box(ready);
        }
        let new_dt = t1.elapsed();

        eprintln!(
            "{defers} defers in one frame (2,800 stamped + 8,400 queued): old(O(N^2) rescan)={:.3} ms -> new(O(1) cursor)={:.3} ms, speedup={:.1}x",
            old_dt.as_secs_f64() * 1e3,
            new_dt.as_secs_f64() * 1e3,
            old_dt.as_secs_f64() / new_dt.as_secs_f64(),
        );
    }
}

// In an isolated process the callback stands in for the title's pool push.
// Keep the real queue, registry, descriptor heap and D3D12 clear.
#[cfg(test)]
mod burst_tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::Instant;

    thread_local! {
        static RETURNED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    }

    extern "system" fn returned(handle: u64) -> u64 {
        RETURNED.with_borrow_mut(|v| v.push(handle));
        0
    }

    #[test]
    #[ignore = "isolated AMD D3D12 heap and slot pool"]
    fn native_ready_burst_preserves_held_slots_and_fifo_order() {
        crate::native_trials::start();
        let split = std::env::var("JAXE_NATIVE_SLOTS").as_deref() == Ok("1");
        const N: usize = 2800;
        let heap = crate::descriptor::test_view_heap_records(N as u32);
        let host = heap.host().unwrap();
        assert!(jaxe_shader::emit::host_is_amd_vendor());
        let h = crate::host::host().unwrap();
        let backing = h.uav_buffer(crate::hostmem::Pool::Copies, 65536).unwrap();
        let handles: Vec<_> = (0..N).map(|i| heap.handle(i as u32).unwrap()).collect();
        let list = h.new_list().unwrap();
        list.note_gpu_work();
        list.close();
        h.execute(&[&list]);
        let fence = crate::host::finished();
        assert!(fence > 0);
        placed(returned as *const () as usize);
        RETURNED.with_borrow_mut(|v| v.reserve(N));
        let repeats = if std::env::var_os("SLOT_TEST_TIMING").is_some() {
            48
        } else {
            0
        };
        for size in [32, N] {
            for pass in 0..=repeats {
                RETURNED.with_borrow_mut(Vec::clear);
                for (i, &slot) in handles[..size].iter().enumerate() {
                    host.test_keep_returning_slot(i as u32, &backing);
                    defer(slot);
                }
                // A registry texture must also remain held until that exact slot returns.
                let held = (pass == 0)
                    .then(|| crate::texevents::hold_returning_test_slot(handles[size - 1]));
                {
                    // Advance just the queue's frame clock to stamp the batch.
                    // Production send() below observes a real completed fence.
                    let mut queue = QUEUE.lock().unwrap();
                    let f = crate::frame::current();
                    assert!(queue.take_ready(f + 2, fence, fence, false).0.is_empty());
                    assert_eq!(queue.stamped, 0);
                    assert!(
                        queue
                            .take_ready(f + 3, fence, fence - 1, false)
                            .0
                            .is_empty()
                    );
                    assert_eq!(queue.stamped, size);
                }
                crate::cardmem::set_room(Some(1024 << 20));
                let mut total = 0u128;
                let mut peak = 0;
                let mut sent = 0;
                let mut calls = 0;
                while sent < size {
                    let begin = Instant::now();
                    send();
                    let ns = begin.elapsed().as_nanos();
                    total += ns;
                    peak = peak.max(ns);
                    calls += 1;
                    let n = RETURNED.with_borrow(Vec::len) - sent;
                    assert_eq!(n, (size - sent).min(if split { 256 } else { usize::MAX }));
                    sent += n;
                    assert_eq!(HAS_WAITING.load(Acquire), sent < size);
                    if pass == 0 {
                        assert!(!waits(handles[sent - 1]));
                        assert!(!host.keeps((sent - 1) as u32));
                        assert_eq!(held.as_ref().unwrap().upgrade().is_some(), sent < size);
                        if sent < size {
                            assert!(host.keeps(sent as u32));
                            assert!(waits(handles[sent]));
                        }
                    }
                }
                assert_eq!(QUEUE.lock().unwrap().stamped, 0);
                assert!(QUEUE.lock().unwrap().entries.is_empty());
                assert_eq!(FRAME[EARLY].load(Relaxed), 0);
                RETURNED.with_borrow(|v| assert_eq!(&v[..], &handles[..size]));
                assert!((0..size as u32).all(|i| !host.keeps(i)));
                if pass != 0 {
                    eprintln!(
                        "burst size={size} pass={pass} calls={calls} peak_ns={peak} total_ns={total}"
                    );
                }
            }
        }
        assert_eq!(
            SPLITS.load(Relaxed),
            if split { 10 * (repeats + 1) } else { 0 }
        );
        if crate::native_trials::profile() || split {
            assert_eq!(
                SUBMIT_RETURNS.count.load(Relaxed),
                (repeats + 1) * (32 + N as u64)
            );
            assert_eq!(
                SUBMIT_RETURNS.largest.load(Relaxed),
                if split { 256 } else { N as u64 }
            );
            assert_eq!(FREE_RETURNS.count.load(Relaxed), 0);
        }
        // SAFETY: the isolated test still owns the live device.
        unsafe { h.device.GetDeviceRemovedReason() }.unwrap();
        assert_eq!(h.log_messages(), None);
    }
}
