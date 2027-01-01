//! Suspend speculative chunks while the submitter drains required lists.
//! No worker holds a list lock while waiting for demand to change.
use super::*;
use std::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct Scope(Vec<Arc<Stream>>);

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::automatic(&ON, "JAXE_TRANSLATE_DEMAND")
}

// No speculative translation during a blocked submission or wide refresh. Another
// submitter can still demand and drain any stream, including a queued one.
pub(crate) fn stall_scope() -> Option<Scope> {
    static ON: OnceLock<bool> = OnceLock::new();
    (crate::perf_flags::automatic(&ON, "JAXE_PAUSE_SPECULATION") && enabled() && on())
        .then(|| activate(Vec::new()))
}

pub(super) fn enter(lists: &[This]) -> Option<Scope> {
    if !enabled() {
        return None;
    }
    let streams: Vec<_> = lists
        .iter()
        .copied()
        .filter(|l| !l.is_null())
        .map(|l| stream(l).clone())
        .collect();
    (!streams.is_empty()).then(|| activate(streams))
}

fn activate(streams: Vec<Arc<Stream>>) -> Scope {
    // Serialize the condition with the workers' check and wait. Count
    // references rather than list addresses so reuse cannot inherit demand.
    let _jobs = lock(&JOBS);
    for s in &streams {
        s.demand.fetch_add(1, Release);
    }
    ACTIVE.fetch_add(1, Release);
    GIVEN.notify_all();
    Scope(streams)
}

impl Drop for Scope {
    fn drop(&mut self) {
        let _jobs = lock(&JOBS);
        for s in &self.0 {
            s.demand.fetch_sub(1, Release);
        }
        ACTIVE.fetch_sub(1, Release);
        GIVEN.notify_all();
    }
}

pub(super) fn paused(s: &Stream) -> bool {
    ACTIVE.load(Acquire) != 0 && s.demand.load(Acquire) == 0
}

pub(super) fn next(jobs: &mut VecDeque<Job>) -> Option<Job> {
    take(jobs, ACTIVE.load(Acquire) != 0)
}

fn take(jobs: &mut VecDeque<Job>, active: bool) -> Option<Job> {
    if !active {
        return jobs.pop_front();
    }
    let index = jobs
        .iter()
        .position(|Job(_, s, ..)| s.demand.load(Acquire) != 0)?;
    jobs.remove(index)
}

#[test]
fn suspended_jobs_resume_in_order_after_nested_demand() {
    let mut jobs: VecDeque<_> = (0..70).map(|id| Job::new(id, Arc::default())).collect();
    let wanted = jobs[60].1.clone();
    wanted.demand.store(2, Release);
    jobs.push_front(Job::new(60, Arc::default())); // same address, older stream
    assert!(Arc::ptr_eq(&take(&mut jobs, true).unwrap().1, &wanted));
    assert!(take(&mut jobs, true).is_none());
    wanted.demand.fetch_sub(1, Release);
    jobs.push_back(Job::new(60, wanted));
    assert_eq!(take(&mut jobs, true).unwrap().0, 60);
    assert_eq!(take(&mut jobs, false).unwrap().0, 60);
    assert_eq!(take(&mut jobs, false).unwrap().0, 0);
}

#[test]
#[ignore = "isolated process with JAXE_NOTED_LISTS=1 and a D3D12 host"]
fn worker_executes_demand_first_and_wakes_on_release() {
    use std::sync::mpsc::channel;
    use std::time::Duration;
    static REPORT: OnceLock<std::sync::mpsc::Sender<u64>> = OnceLock::new();
    unsafe fn report(_: This, args: *mut u64) {
        // SAFETY: append writes exactly one argument after the header.
        let _ = REPORT.get().unwrap().send(unsafe { *args });
    }
    assert!(on());
    let (tx, rx) = channel::<u64>();
    REPORT.set(tx).unwrap();
    let jobs: Vec<Arc<Stream>> = vec![Arc::default(), Arc::default()];
    let pause = if jaxe_core::config::frame_feature("JAXE_PAUSE_SPECULATION") {
        stall_scope().unwrap()
    } else {
        activate(Vec::new())
    };
    let demand = activate(vec![jobs[1].clone()]);
    {
        let mut queue = lock(&JOBS);
        for (i, s) in jobs.iter().enumerate() {
            let mut chunk = vec![];
            append(&mut chunk, report, |w| w.push(i as u64));
            lock(&s.line).chunks.push_back(chunk);
            queue.push_back(Job::new(0, s.clone()));
        }
        GIVEN.notify_all();
    }
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
    assert!(rx.try_recv().is_err());
    drop(demand);
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(50)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    drop(pause);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), 0);
    for s in jobs {
        let mut line = lock(&s.line);
        while line.running {
            line = s.ended.wait(line).unwrap();
        }
        assert!(line.chunks.is_empty());
    }
}
