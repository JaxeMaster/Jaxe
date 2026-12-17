//! Submitted lifetime of an in-place TLAS. A recording-time Structure can
//! describe a different build than the one the GPU will see. Its GPU address
//! is already stable in Jaxe. Pin the bottom levels and triangle copies of
//! the submitted build as well, without modifying a closed command list.
use super::{Holds, HostList, Range, Structure};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_RT_CURRENT_FRAME").as_deref() == Ok("1");
        if on {
            tracing::info!(
                "AMD RT: stable instance arrays and submit-ordered TLAS dependencies enabled"
            );
        }
        on
    })
}

// Owned by the instance array. The contents refer only to bottom levels.
// A freed title address gets a fresh slot, even if an old list runs later.
#[derive(Default)]
pub(super) struct Slot(Mutex<Option<Arc<Submitted>>>);

struct Submitted {
    frame: u64,
    gpu: u64,
    offset: u64,
    holds: Option<Arc<Holds>>,
    copies: Option<Arc<Vec<Arc<Range>>>>,
}

impl Slot {
    fn snapshot(&self) -> Option<Arc<Submitted>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn publish(&self, next: Arc<Submitted>) -> Option<Arc<Submitted>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(next)
    }

    fn source(&self, gpu: u64, offset: u64) -> Option<Arc<Submitted>> {
        self.snapshot()
            .filter(|s| s.gpu == gpu && s.offset == offset)
    }
}

fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

static BUILDS: AtomicU64 = AtomicU64::new(0);
static BINDS: AtomicU64 = AtomicU64::new(0);
static PINNED: AtomicU64 = AtomicU64::new(0);
static UNSEEN: AtomicU64 = AtomicU64::new(0);
static MOVED: AtomicU64 = AtomicU64::new(0);
pub(super) static RACES: AtomicU64 = AtomicU64::new(0);

pub(super) fn build(
    list: &HostList,
    gpu: u64,
    array: Option<&Arc<Range>>,
    holds: &Option<Arc<Holds>>,
    copies: &Option<Arc<Vec<Arc<Range>>>>,
    source: Option<(u64, &Arc<Range>)>,
) {
    let Some((slot, offset)) = array.and_then(|a| Some((a.submitted.clone()?, a.at))) else {
        return;
    };
    let source = source.and_then(|(gpu, r)| Some((r.submitted.clone()?, gpu, r.at)));
    let holds = holds.clone();
    let copies = copies.clone();
    // Resetting an unsubmitted list only drops the closure. A replay
    // publishes again, in the same order as that list's builds and reads.
    list.defer_host(move || {
        // A copy reads its source at submission. Do not retain source and
        // destination locks together, even for an in-place operation.
        let from = source.as_ref().and_then(|(s, gpu, at)| s.source(*gpu, *at));
        let next = Arc::new(Submitted {
            frame: from
                .as_ref()
                .map_or_else(|| crate::queue::presented() + 1, |s| s.frame),
            gpu,
            offset,
            holds: from.as_ref().map_or(&holds, |s| &s.holds).clone(),
            copies: from.as_ref().map_or(&copies, |s| &s.copies).clone(),
        });
        let old = slot.publish(next);
        if let Some(old) = old {
            // Previous submissions may still be reading these buffers.
            crate::host::retire(old);
        }
        BUILDS.fetch_add(1, Relaxed);
    });
}

pub(super) fn bind(list: &HostList, s: &Structure, hash: &str, view: u32) {
    let Some(array) = s.range.as_ref() else {
        return;
    };
    let Some(slot) = array.submitted.clone() else {
        return;
    };
    let (gpu, offset) = (s.gpu, array.at);
    let holds = s.holds.clone();
    let copies = s.ranges.clone();
    let probe = hash == "f22a76fcb967ee59" && crate::lighting_probe::chain_enabled();
    list.defer_host(move || {
        let frame = crate::queue::presented() + 1;
        BINDS.fetch_add(1, Relaxed);
        let current = slot.snapshot();
        let mut pinned = false;
        let mut moved = false;
        let mut age = None;
        if let Some(now) = current {
            moved = now.gpu != gpu || now.offset != offset;
            if moved {
                // A captured root VA cannot be redirected at submit time.
                MOVED.fetch_add(1, Relaxed);
            } else {
                age = frame.checked_sub(now.frame);
            }
            if !same(&holds, &now.holds) || !same(&copies, &now.copies) {
                crate::host::retire(now);
                PINNED.fetch_add(1, Relaxed);
                pinned = true;
            }
        } else {
            UNSEEN.fetch_add(1, Relaxed);
        }
        if probe {
            crate::lighting_probe::injection::rt_view(frame, view, age, pinned, moved);
        }
    });
}

pub(crate) fn report() {
    let binds = BINDS.swap(0, Relaxed);
    let builds = BUILDS.swap(0, Relaxed);
    if binds != 0 || builds != 0 {
        tracing::info!(
            builds,
            binds,
            extra_pins = PINNED.swap(0, Relaxed),
            no_submitted_build = UNSEEN.swap(0, Relaxed),
            address_mismatch = MOVED.swap(0, Relaxed),
            allocation_races_avoided = RACES.swap(0, Relaxed),
            "AMD RT: submitted TLAS dependencies"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn build_at(frame: u64) -> Arc<Submitted> {
        Arc::new(Submitted {
            frame,
            gpu: 9,
            offset: 16,
            holds: None,
            copies: Some(Arc::new(vec![])),
        })
    }

    #[test]
    fn submitted_order_wins_and_replay_republishes() {
        let slot = Slot::default();
        let recorded_first = build_at(20);
        let recorded_last = build_at(19);
        assert!(slot.snapshot().is_none());
        assert!(slot.publish(recorded_last.clone()).is_none());
        let prior = slot.publish(recorded_first.clone()).unwrap();
        assert!(Arc::ptr_eq(&prior, &recorded_last));
        assert!(same(
            &recorded_first.copies,
            &slot.snapshot().unwrap().copies
        ));
        assert!(!same(&recorded_first.copies, &prior.copies));
        slot.publish(recorded_last.clone());
        assert!(Arc::ptr_eq(&slot.snapshot().unwrap(), &recorded_last));
    }
    #[test]
    fn matching_source_requires_gpu_and_array_and_address_generation() {
        let old = Slot::default();
        old.publish(build_at(13));
        assert_eq!(old.source(9, 16).unwrap().frame, 13);
        assert!(old.source(9, 32).is_none());
        assert!(old.source(7, 16).is_none());
        let reused = Slot::default();
        assert!(reused.source(9, 16).is_none());
    }
    #[test]
    fn held_snapshot_retains_the_actual_triangle_ranges() {
        let slot = Slot::default();
        let a = build_at(5);
        let weak = Arc::downgrade(a.copies.as_ref().unwrap());
        slot.publish(a);
        let live = slot.snapshot().unwrap();
        drop(slot.publish(build_at(6)));
        assert!(weak.upgrade().is_some());
        drop(live);
        assert!(weak.upgrade().is_none());
    }
}
