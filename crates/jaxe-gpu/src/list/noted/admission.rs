//! Prefer submitted work already in the queue. Workers always take the
//! front job, including when every submitted stream is already running.
use super::*;

const WINDOW: usize = 32;

pub(super) fn prefer(lists: &[This]) {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    if lists.is_empty() || !crate::perf_flags::trial(&ACTIVE, "JAXE_SUBMITTED_FIRST") {
        return;
    }

    prefer_queued(&JOBS, lists);
}

fn prefer_queued(queue: &Mutex<VecDeque<Job>>, lists: &[This]) {
    // Bound both sides of the search. Never stall the submitter behind a
    // worker or allocate a demand list while the queue is locked.
    let mut ids = [0; WINDOW];
    let mut count = 0;
    for &list in lists.iter().take(WINDOW) {
        if !list.is_null() {
            ids[count] = list as usize;
            count += 1;
        }
    }
    if count == 0 {
        return;
    }
    let ids = &mut ids[..count];
    ids.sort_unstable();
    if let Ok(mut jobs) = queue.try_lock() {
        let moved = promote(&mut jobs, ids);
        drop(jobs);
        if moved != 0 {
            crate::work::SUBMITTED_PROMOTIONS.fetch_add(moved, Relaxed);
        }
    }
}

fn promote(jobs: &mut VecDeque<Job>, sorted_ids: &[usize]) -> u64 {
    // Keep FIFO within each group. Moving a match to the end of the
    // promoted prefix leaves every unexamined index unchanged.
    let mut next = 0;
    let mut moved = 0;
    for i in 0..jobs.len().min(WINDOW) {
        if sorted_ids.binary_search(&jobs[i].0).is_ok() {
            if i != next {
                let job = jobs.remove(i).unwrap();
                jobs.insert(next, job);
                moved += 1;
            }
            next += 1;
        }
    }
    moved
}

#[cfg(test)]
fn job(id: usize) -> Job {
    Job::new(id, Arc::default())
}

#[test]
fn workers_can_take_background_work_while_submitted_jobs_run() {
    let mut jobs = VecDeque::from([job(4), job(8), job(5), job(9)]);
    assert_eq!(promote(&mut jobs, &[5, 5, 8]), 2);
    assert_eq!(jobs.pop_front().unwrap().0, 8);
    assert_eq!(jobs.pop_front().unwrap().0, 5);
    assert_eq!(promote(&mut jobs, &[5, 8]), 0);
    assert_eq!(jobs.pop_front().unwrap().0, 4);
    assert_eq!(jobs.pop_front().unwrap().0, 9);
}

#[test]
fn later_jobs_stay_in_place_outside_the_search_window() {
    let mut jobs: VecDeque<_> = (1..=WINDOW + 1).map(job).collect();
    promote(&mut jobs, &[WINDOW, WINDOW + 1]);
    assert_eq!(jobs.pop_front().unwrap().0, WINDOW);
    assert!(
        jobs.into_iter()
            .map(|j| j.0)
            .eq((1..WINDOW).chain([WINDOW + 1]))
    );
}

#[test]
fn a_busy_queue_keeps_fifo_and_a_later_submit_can_promote() {
    let queue = Mutex::new(VecDeque::from([job(1), job(2), job(3)]));
    let lists = [3 as This, std::ptr::null_mut(), 2 as This];
    let held = lock(&queue);
    prefer_queued(&queue, &lists);
    assert_eq!(held[0].0, 1);
    drop(held);
    prefer_queued(&queue, &lists);
    assert!(lock(&queue).iter().map(|j| j.0).eq([2, 3, 1]));
}
