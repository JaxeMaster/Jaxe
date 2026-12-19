//! One example of a slow request per status report. This is measured across
//! one worker's job, not the status entry, which can wait for many requests.
//! Do not log paths, offsets, asset names or buffer addresses.
use super::super::{Job, MEMORY_SOURCE};
use super::{Phase, Served, Stamp};
use std::cell::Cell;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Copy, Default)]
struct Times {
    read: Duration,
    decode: Duration,
    store: Duration,
}

#[derive(Clone, Copy)]
struct Sample {
    total: Duration,
    queued: Duration,
    times: Times,
    backlog: usize,
    bytes: u32,
    memory: bool,
    served: Served,
}

thread_local! {
    static WORK: Cell<Option<Times>> = const {Cell::new(None)};
}
static SLOW: Mutex<Option<Sample>> = Mutex::new(None);

pub(in super::super) fn begin() {
    WORK.set(Some(Times::default()));
}

// Write wraps reads, decoding and store operations. Leave it in the residual
// instead of charging nested intervals twice.
pub(super) fn timed<T>(phase: Phase, f: impl FnOnce() -> T) -> T {
    if matches!(phase, Phase::Write) || WORK.get().is_none() {
        return f();
    }
    let start = Stamp::now();
    let result = f();
    if let Some(mut t) = WORK.get() {
        let elapsed = start.elapsed();
        match phase {
            Phase::Read => t.read += elapsed,
            Phase::Unpack | Phase::Inflate => t.decode += elapsed,
            Phase::Store => t.store += elapsed,
            Phase::Write => {}
        }
        WORK.set(Some(t));
    }
    result
}

pub(in super::super) fn finish(job: &Job, queued: Duration, served: Served) {
    let total = job.queued.elapsed();
    let Some(times) = WORK.take() else { return };
    // Only slow requests contend, and no worker waits for the sampler.
    if total >= Duration::from_millis(100)
        && let Ok(mut slot) = SLOW.try_lock()
    {
        keep(
            &mut slot,
            Sample {
                total,
                queued,
                times,
                served,
                backlog: job.backlog,
                bytes: job.request.source_size,
                memory: job.request.options & MEMORY_SOURCE != 0,
            },
        );
    }
}

fn keep(slot: &mut Option<Sample>, sample: Sample) {
    if slot.is_none_or(|s| s.total < sample.total) {
        *slot = Some(sample);
    }
}

impl Sample {
    fn other(self) -> Duration {
        self.total
            .saturating_sub(self.queued + self.times.read + self.times.decode + self.times.store)
    }

    fn source(self) -> &'static str {
        match (self.served, self.memory) {
            (Served::Stored, _) => "cache",
            (_, true) => "memory",
            _ => "file",
        }
    }
}

pub(super) fn report() {
    let Some(s) = SLOW.try_lock().ok().and_then(|mut slot| slot.take()) else {
        return;
    };
    let ms = |t: Duration| t.as_secs_f64() * 1000.0;
    tracing::info!(
        source = s.source(),
        source_bytes = s.bytes,
        lane_backlog = s.backlog,
        failed = matches!(s.served, Served::Failed),
        total_ms = format_args!("{:.2}", ms(s.total)),
        queue_ms = format_args!("{:.2}", ms(s.queued)),
        read_ms = format_args!("{:.2}", ms(s.times.read)),
        decode_ms = format_args!("{:.2}", ms(s.times.decode)),
        cache_ms = format_args!("{:.2}", ms(s.times.store)),
        other_ms = format_args!("{:.2}", ms(s.other())),
        "slow storage request"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "isolated run with the shared slow request slot and logger"]
    fn delayed_memory_read_reports_queue_time_once() {
        use crate::modules::dstorage::{QueuedRequest, Request, read_into};
        jaxe_core::logging::init();
        let data = [1u8; 32];
        let mut dest = [0u8; 32];
        let request = Request {
            options: MEMORY_SOURCE,
            destination: dest.as_mut_ptr().cast(),
            _page_offset: 0,
            destination_size: 32,
            source: data.as_ptr().cast(),
            source_size: 32,
            offset: 0,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        let mut job = Job {
            lane: 0,
            seq: 0,
            request: QueuedRequest::new(request),
            into: None,
            staging: 0,
            queued: Stamp::now(),
            class: 0,
            backlog: 1,
        };
        let queue = Duration::from_millis(240);
        job.queued -= queue;
        begin();
        read_into(&job.request, &mut dest).unwrap();
        finish(&job, queue, Served::Plain);
        assert_eq!(dest, data);
        let sample = SLOW.lock().unwrap().unwrap();
        assert_eq!(sample.source(), "memory");
        assert_eq!(sample.queued, queue);
        assert!(sample.total >= queue + sample.times.read);
        report();
        assert!(SLOW.lock().unwrap().is_none());
        report();
    }

    #[test]
    fn slow_request_keeps_one_job_and_excludes_memory_and_cache_from_file_reads() {
        let ms = Duration::from_millis;
        let s = Sample {
            total: ms(250),
            queued: ms(200),
            times: Times {
                read: ms(2),
                decode: ms(30),
                store: ms(3),
            },
            backlog: 4,
            bytes: 128,
            memory: false,
            served: Served::Decoded,
        };
        let mut slot = None;
        keep(&mut slot, s);
        keep(
            &mut slot,
            Sample {
                total: ms(120),
                queued: ms(1),
                memory: true,
                ..s
            },
        );
        let slow = slot.unwrap();
        assert_eq!(slow.other(), ms(15));
        assert_eq!(slow.source(), "file");
        assert_eq!(Sample { memory: true, ..s }.source(), "memory");
        assert_eq!(
            Sample {
                served: Served::Stored,
                ..s
            }
            .source(),
            "cache"
        );
        assert_eq!(Sample { total: ms(1), ..s }.other(), Duration::ZERO);
    }

    #[test]
    fn nested_destination_work_does_not_duplicate_phase_times() {
        begin();
        let value = timed(Phase::Write, || timed(Phase::Read, || 42));
        assert_eq!(value, 42);
        assert!(WORK.get().is_some());
        begin();
        let reset = WORK.take().unwrap();
        assert_eq!(reset.read + reset.store + reset.decode, Duration::ZERO);
        assert_eq!(timed(Phase::Store, || 7), 7);
        assert!(WORK.get().is_none());
    }
}
