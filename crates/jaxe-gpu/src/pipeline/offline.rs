//! Diagnostics for the standalone precompile command. The game has no
//! worker records. Never wait for the pipeline queue to explain a timeout.
use super::estimate::{Batch, Phase};
use std::fmt::Write;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

static WORKERS: OnceLock<Vec<Mutex<Worker>>> = OnceLock::new();

pub(super) fn pool(count: usize) -> &'static [Mutex<Worker>] {
    WORKERS.get_or_init(|| (0..count).map(|_| Mutex::default()).collect())
}

#[derive(Default)]
pub(super) struct Worker {
    pub handle: Option<JoinHandle<()>>,
    active: String,
    last: String,
    completed: Option<Instant>,
}

impl Worker {
    pub fn start(&mut self, key: &str) {
        key.clone_into(&mut self.active);
    }

    pub fn finish(&mut self) {
        std::mem::swap(&mut self.active, &mut self.last);
        self.active.clear();
        self.completed = Some(Instant::now());
    }
}

fn describe(workers: &[Mutex<Worker>]) -> String {
    let mut text = String::new();
    let mut last = None;
    for (id, worker) in workers.iter().enumerate() {
        let Ok(worker) = worker.try_lock() else {
            let _ = write!(text, " worker[{id}]=unavailable");
            continue;
        };
        let status = match &worker.handle {
            None => "not started",
            Some(handle) if handle.is_finished() => "exited",
            Some(_) if worker.active.is_empty() => "idle",
            Some(_) => "running",
        };
        let _ = write!(text, " worker[{id}]={status}");
        if !worker.active.is_empty() {
            let _ = write!(text, "({})", worker.active);
        }
        if let Some(at) = worker.completed
            && last.as_ref().is_none_or(|(time, _)| at > *time)
        {
            last = Some((at, worker.last.clone()));
        }
    }
    let key = last.as_ref().map_or("none", |(_, key)| key.as_str());
    format!("last completed={key}{text}")
}

pub(super) fn stalled(batch: Batch) -> String {
    let p = batch.active;
    let mut error = format!(
        "precompile stalled during {} ({}) after 60s without progress",
        p.title(),
        p.count()
    );
    for row in batch.rows() {
        let kind = match row.phase {
            Phase::Listing => continue,
            Phase::Shaders => "shaders",
            Phase::Pipelines => "pipelines",
        };
        let _ = write!(
            error,
            ", {kind} outstanding={}",
            row.total.saturating_sub(row.done)
        );
    }
    let workers = WORKERS.get().map_or(&[][..], Vec::as_slice);
    format!(
        "{error}, {}, {}, {}",
        super::compile::driver_activity(),
        describe(workers),
        super::blobs::removal_note()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_last_pipeline_reports_the_outstanding_count() {
        let batch = Batch::new(true, (10, 10), (60620, 60621));
        let error = stalled(batch);
        assert!(error.contains("60620 / 60621"), "{error}");
        assert!(error.contains("pipelines outstanding=1"), "{error}");
        assert!(error.contains("pipelines: "), "{error}");
        assert!(!batch.active.complete());
        assert!(Batch::new(true, (10, 10), (60621, 60621)).active.complete());
    }

    #[test]
    fn stalled_translation_reports_both_queues() {
        let error = stalled(Batch::new(true, (8, 10), (102296, 104053)));
        assert!(error.contains("shaders outstanding=2"), "{error}");
        assert!(error.contains("pipelines outstanding=1757"), "{error}");
        assert!(!stalled(Batch::new(false, (0, 0), (0, 0))).contains("outstanding="));
    }

    #[test]
    fn exited_worker_keeps_unfinished_key_separate_from_last_completion() {
        let mut worker = Worker::default();
        worker.start("first");
        worker.finish();
        worker.start("unfinished");
        let handle = std::thread::spawn(|| {});
        let start = Instant::now();
        while !handle.is_finished() {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        worker.handle = Some(handle);
        let workers = [Mutex::new(worker), Mutex::default()];
        let text = describe(&workers);
        assert!(text.contains("last completed=first"), "{text}");
        assert!(text.contains("worker[0]=exited(unfinished)"), "{text}");
        assert!(text.contains("worker[1]=not started"), "{text}");
        let _busy = workers[0].lock().unwrap();
        assert!(describe(&workers).contains("worker[0]=unavailable"));
    }
}
