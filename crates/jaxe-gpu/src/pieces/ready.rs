//! Completed geometry uploads. Producers publish under the piece registry
//! lock, after checking the piece ID. Nothing holding the queue lock may
//! acquire the registry or call the driver. This keeps the submitter out of
//! buffer creation, even when it must collect copies from other loaders.

use super::{MOST, WAIT_TIMEOUTS, WAITS, add};
use crate::host::CopyUp;
#[cfg(feature = "bench")]
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

static QUEUE: OnceLock<Option<Queue<CopyUp>>> = OnceLock::new();

pub(super) fn queue() -> Option<&'static Queue<CopyUp>> {
    QUEUE
        .get_or_init(|| {
            let enabled = std::env::var("JAXE_PIECES_QUEUE")
                .is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
            enabled.then(|| {
                tracing::info!("JAXE_PIECES_QUEUE=1: independent geometry upload queue");
                Queue::new()
            })
        })
        .as_ref()
}

#[cfg(feature = "bench")]
static PEAKS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
#[cfg(feature = "bench")]
static DEFERRED: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "bench")]
pub(super) fn sample(wait: Duration, settle: Duration, drain: Duration, deferred: bool) {
    if deferred {
        DEFERRED.fetch_add(1, Relaxed);
    }
    for (peak, elapsed) in PEAKS.iter().zip([wait, settle, drain]) {
        let us = elapsed.as_micros() as u64;
        if us > peak.load(Relaxed) {
            peak.fetch_max(us, Relaxed);
        }
    }
}

#[cfg(feature = "bench")]
pub(crate) fn report() {
    let Some(queue) = QUEUE.get() else { return };
    let (copies, waiting_bytes) = queue.as_ref().map_or((0, 0), |queue| {
        let batch = queue.lock();
        (batch.published, batch.charged)
    });
    let [registry_us, settle_us, drain_us] = PEAKS.each_ref().map(|p| p.swap(0, Relaxed));
    tracing::info!(
        enabled = queue.is_some(),
        deferred = DEFERRED.load(Relaxed),
        copies,
        waiting_bytes,
        registry_us,
        settle_us,
        drain_us,
        "geometry upload queue totals"
    );
}

struct Batch<T> {
    copies: Vec<T>,
    // A loader may still be filling a reservation when a submission drains
    // earlier copies. Only subtract the bytes actually drained or cancelled.
    charged: u64,
    ready: u64,
    published: u64,
}

pub(super) struct Queue<T> {
    batch: Mutex<Batch<T>>,
    room: Condvar,
}

impl<T> Queue<T> {
    fn new() -> Self {
        Self {
            batch: Mutex::new(Batch {
                copies: Vec::new(),
                charged: 0,
                ready: 0,
                published: 0,
            }),
            room: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Batch<T>> {
        self.batch.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(any(test, feature = "diagnostics"))]
    pub(super) fn waiting(&self) -> u64 {
        self.lock().charged
    }

    pub(super) fn reserve(&self, len: u64) {
        self.reserve_with(len, || add(WAITS, 1));
    }

    fn reserve_with(&self, len: u64, on_wait: impl FnOnce()) {
        let mut batch = self.lock();
        let full = |b: &mut Batch<T>| b.charged != 0 && b.charged + len > MOST;
        if full(&mut batch) {
            on_wait();
            let result = self
                .room
                .wait_timeout_while(batch, Duration::from_secs(1), full)
                .unwrap_or_else(|e| e.into_inner());
            batch = result.0;
            if result.1.timed_out() {
                add(WAIT_TIMEOUTS, 1);
            }
        }
        batch.charged += len;
    }

    pub(super) fn cancel(&self, len: u64) {
        let mut batch = self.lock();
        batch.charged -= len;
        drop(batch);
        self.room.notify_all();
    }

    pub(super) fn publish(&self, copy: T, len: u64) {
        let mut batch = self.lock();
        batch.copies.push(copy);
        batch.ready += len;
        batch.published += 1;
    }

    pub(super) fn drain(&self) -> Vec<T> {
        let mut batch = self.lock();
        if batch.copies.is_empty() {
            return Vec::new();
        }
        let copies = std::mem::take(&mut batch.copies);
        batch.charged -= batch.ready;
        batch.ready = 0;
        drop(batch);
        self.room.notify_all();
        copies
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_preserves_inflight_reservations_and_publication_order() {
        let q = Queue::new();
        q.reserve(37);
        q.reserve(13);
        q.reserve(26);
        q.publish(2, 13);
        q.publish(1, 37);
        assert_eq!(q.drain(), [2, 1]);
        assert_eq!(q.waiting(), 26);
        assert!(q.drain().is_empty());
        q.publish(3, 26);
        assert_eq!(q.drain(), [3]);
        assert_eq!(q.waiting(), 0);
    }

    #[test]
    fn drain_and_cancel_wake_a_producer_at_the_byte_limit() {
        use std::sync::mpsc::channel;
        for cancel in [false, true] {
            let q = Queue::new();
            q.reserve(MOST);
            if !cancel {
                q.publish(1, MOST);
            }
            let (waiting, started) = channel();
            let (sent, received) = channel();
            std::thread::scope(|s| {
                s.spawn(|| {
                    q.reserve_with(1, || waiting.send(()).unwrap());
                    sent.send(()).unwrap();
                });
                started.recv_timeout(Duration::from_secs(2)).unwrap();
                if cancel {
                    q.cancel(MOST);
                } else {
                    assert_eq!(q.drain(), [1]);
                }
                received.recv_timeout(Duration::from_millis(500)).unwrap();
            });
            assert_eq!(q.waiting(), 1);
        }
    }

    #[test]
    fn cancelled_upload_does_not_consume_a_later_reservation() {
        let q = Queue::new();
        q.reserve(19);
        assert!(q.drain().is_empty());
        q.reserve(31);
        q.publish(7, 31);
        q.cancel(19);
        assert_eq!(q.waiting(), 31);
        assert_eq!(q.drain(), [7]);
        assert_eq!(q.waiting(), 0);
    }
}
