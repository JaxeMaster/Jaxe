//! Match actual wait lifetimes to live compiler jobs, including waits
//! beginning after the worker dequeued the job. No locks across compilation.
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::System::Threading::*;

#[derive(Default)]
struct Job {
    worker: Option<u32>,
    waiters: usize,
    restore: Option<i32>,
}

static JOBS: Mutex<BTreeMap<usize, Job>> = Mutex::new(BTreeMap::new());

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_PIPELINE_INHERIT").as_deref() != Ok("0"))
}

impl Job {
    fn adjust(&mut self) {
        let Some(id) = self.worker else { return };
        let boost = self.waiters > 0;
        if boost == self.restore.is_some() {
            return;
        }
        // SAFETY: the worker registers its own ID and cannot leave this job
        // before taking JOBS again. The handle never outlives this call.
        unsafe {
            let handle = OpenThread(
                THREAD_QUERY_LIMITED_INFORMATION | THREAD_SET_LIMITED_INFORMATION,
                0,
                id,
            );
            if handle.is_null() {
                return;
            }
            let current = GetThreadPriority(handle);
            if boost {
                let target = crate::perf_flags::wait_boost_level().0;
                if current < target && SetThreadPriority(handle, target) != 0 {
                    self.restore = Some(current);
                }
            } else if let Some(old) = self.restore
                && SetThreadPriority(handle, old) != 0
            {
                self.restore = None;
            }
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
    }
}

pub(super) struct Guard {
    key: usize,
    worker: bool,
}

impl Guard {
    fn enter(key: usize, worker: bool) -> Self {
        let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let job = jobs.entry(key).or_default();
        if worker {
            // SAFETY: reads the calling thread ID.
            job.worker = Some(unsafe { GetCurrentThreadId() });
        } else {
            job.waiters += 1;
        }
        job.adjust();
        Self { key, worker }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = jobs.get_mut(&self.key) else {
            return;
        };
        if self.worker {
            // Restore directly even if opening a thread handle failed when
            // the last waiter timed out.
            if let Some(old) = job.restore.take() {
                // SAFETY: worker guards are scoped to this compiler thread.
                unsafe {
                    SetThreadPriority(GetCurrentThread(), old);
                }
            }
            job.worker = None;
        } else {
            job.waiters -= 1;
            job.adjust();
        }
        if job.worker.is_none() && job.waiters == 0 {
            jobs.remove(&self.key);
        }
    }
}

/// Whether a title thread waits for the pipeline this worker is making.
pub(super) fn awaited() -> bool {
    // SAFETY: reads the calling thread ID.
    let me = Some(unsafe { GetCurrentThreadId() });
    let jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.values().any(|job| job.worker == me && job.waiters > 0)
}

pub(super) fn enter(p: &super::make::Pending, worker: bool) -> Option<Guard> {
    enabled().then(|| Guard::enter(std::ptr::from_ref(p) as usize, worker))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_waiters_share_a_boost_and_worker_exit_restores_priority() {
        use std::sync::mpsc::channel;
        let (ask, requests) = channel::<bool>();
        let (report, priority) = channel();
        let thread = std::thread::spawn(move || {
            // SAFETY: operates only on this disposable compiler thread.
            unsafe {
                assert_ne!(
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL),
                    0
                );
            }
            let mut work = Some(Guard::enter(1, true));
            for finish in requests {
                if finish {
                    drop(work.take());
                }
                // SAFETY: reads the current thread's priority.
                report
                    .send(unsafe { GetThreadPriority(GetCurrentThread()) })
                    .unwrap();
            }
        });
        let check = |finish, expected| {
            ask.send(finish).unwrap();
            assert_eq!(priority.recv().unwrap(), expected);
        };
        let base = THREAD_PRIORITY_BELOW_NORMAL;
        let high = crate::perf_flags::wait_boost_level().0;
        check(false, base);
        let first = Guard::enter(1, false);
        let second = Guard::enter(1, false);
        check(false, high);
        drop(first);
        check(false, high);
        drop(second);
        check(false, base);
        let waiting = Guard::enter(1, false);
        check(false, high);
        check(true, base);
        drop(waiting);
        drop(ask);
        thread.join().unwrap();
        assert!(!JOBS.lock().unwrap().contains_key(&1));
    }
}
