//! Observe AVX-only startup and early loading without changing watchdogs.
//! Use the thread that would otherwise be blocked joining title-main.
use super::{HANDLED, bmi};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, WaitForSingleObject};

static WATCHING: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);
static DECLINED: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);
static CODE_TICKS: AtomicU64 = AtomicU64::new(0);
static PAGE_CHECKS: AtomicU64 = AtomicU64::new(0);
static REGION_TICKS: AtomicU64 = AtomicU64::new(0);
static REGION_CHECKS: AtomicU64 = AtomicU64::new(0);
static WIDE_CALLS: AtomicU64 = AtomicU64::new(0);

// Count translated operations separately from exceptions. Publish one
// batch per 4096 calls per thread, never a shared increment per lane.
#[inline]
pub(super) fn wide_call() {
    thread_local! {
        static LOCAL: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
    }
    if WATCHING.load(Relaxed) {
        LOCAL.with(|v| {
            let next = (v.get() + 1) & 4095;
            v.set(next);
            if next == 0 {
                WIDE_CALLS.fetch_add(4096, Relaxed);
            }
        });
    }
}

pub(in crate::console_insn) fn begin_code_check() -> Option<i64> {
    if !WATCHING.load(Relaxed) {
        return None;
    }
    let mut now = 0;
    // SAFETY: local output on the dispatcher's clock.
    unsafe { QueryPerformanceCounter(&mut now) };
    Some(now)
}

pub(in crate::console_insn) fn end_code_check(began: Option<i64>, bounded: bool) {
    if let Some(began) = began {
        let mut end = 0;
        // SAFETY: local output on the same clock as begin_code_check.
        unsafe { QueryPerformanceCounter(&mut end) };
        let elapsed = end.saturating_sub(began).max(0) as u64;
        CODE_TICKS.fetch_add(elapsed, Relaxed);
        if !bounded {
            REGION_TICKS.fetch_add(elapsed, Relaxed);
        }
        let counter = if bounded {
            &PAGE_CHECKS
        } else {
            &REGION_CHECKS
        };
        counter.fetch_add(1, Relaxed);
    }
}

// The join thread takes one (thread, instruction) pair per poll. A
// handler claims an empty slot before reading its thread ID. Contenders
// never wait and never write half of another thread's observation.
#[derive(Default)]
struct ThreadSample {
    state: AtomicU8,
    thread: AtomicU32,
    ip: AtomicU64,
}

static THREAD_SAMPLE: ThreadSample = ThreadSample {
    state: AtomicU8::new(0),
    thread: AtomicU32::new(0),
    ip: AtomicU64::new(0),
};

impl ThreadSample {
    const EMPTY: u8 = 0;
    const WRITING: u8 = 1;
    const READY: u8 = 2;

    fn offer(&self, ip: u64) {
        if self.state.load(Relaxed) != Self::EMPTY
            || self
                .state
                .compare_exchange(Self::EMPTY, Self::WRITING, Acquire, Relaxed)
                .is_err()
        {
            return;
        }
        // SAFETY: reads the calling thread ID without touching its handle.
        self.thread.store(unsafe { GetCurrentThreadId() }, Relaxed);
        self.ip.store(ip, Relaxed);
        self.state.store(Self::READY, Release);
    }

    // Only the observing join thread consumes the slot.
    fn take(&self) -> Option<(u32, u64)> {
        if self.state.load(Acquire) != Self::READY {
            return None;
        }
        let pair = (self.thread.load(Relaxed), self.ip.load(Relaxed));
        self.state.store(Self::EMPTY, Release);
        Some(pair)
    }
}

fn thread_sites(samples: &[(u32, u64)]) -> Vec<(u32, String, usize)> {
    let mut counts = std::collections::BTreeMap::new();
    for &pair in samples {
        *counts.entry(pair).or_insert(0usize) += 1;
    }
    let mut pairs: Vec<_> = counts.into_iter().collect();
    pairs.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    pairs
        .into_iter()
        // Keep more of each interval on diagnostic AVX1 runs. Rank on
        // the observer, with no additional work in the fault handler.
        .take(if super::functions::stream() { 32 } else { 8 })
        .map(|((thread, ip), n)| (thread, crate::locate(ip as usize), n))
        .collect()
}

// Called by the exception dispatcher. No formatting, logging or lock here.
pub(in crate::console_insn) fn record(ip: u64, handled: bool, began: i64) {
    if !WATCHING.load(Relaxed) {
        return;
    }
    let mut end = 0;
    // SAFETY: local output, same clock as the dispatcher.
    unsafe { QueryPerformanceCounter(&mut end) };
    TICKS.fetch_add(end.saturating_sub(began).max(0) as u64, Relaxed);
    LAST.store(ip, Relaxed);
    if handled {
        THREAD_SAMPLE.offer(ip);
    } else {
        DECLINED.fetch_add(1, Relaxed);
    }
}

// Poll the most recent fault off the exception path. A long pause at
// one site contributes only once unless another check has run.
fn frequent_sites(samples: &[u64]) -> Vec<(String, usize)> {
    let mut counts = std::collections::BTreeMap::new();
    for &ip in samples {
        *counts.entry(ip).or_insert(0usize) += 1;
    }
    let mut sites: Vec<_> = counts.into_iter().collect();
    sites.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
    sites
        .into_iter()
        .take(5)
        .map(|(ip, n)| (crate::locate(ip as usize), n))
        .collect()
}

// Windowed counters continue after a black loading frame. The join thread
// polls only atomics here. It never suspends a worker after first present.
#[derive(Clone, Copy, Default)]
struct Snapshot {
    frames: u64,
    bmi: usize,
    vector: usize,
    wide_calls: u64,
    declined: u64,
    ticks: u64,
    code: u64,
    pages: u64,
    regions: u64,
    region_ticks: u64,
}

impl Snapshot {
    fn read(frames: u64) -> Self {
        Self {
            frames,
            bmi: bmi::HANDLED.load(Relaxed),
            vector: HANDLED.load(Relaxed),
            wide_calls: WIDE_CALLS.load(Relaxed),
            declined: DECLINED.load(Relaxed),
            ticks: TICKS.load(Relaxed),
            code: CODE_TICKS.load(Relaxed),
            pages: PAGE_CHECKS.load(Relaxed),
            regions: REGION_CHECKS.load(Relaxed),
            region_ticks: REGION_TICKS.load(Relaxed),
        }
    }
    fn since(self, prev: Self) -> Self {
        Self {
            frames: self.frames.wrapping_sub(prev.frames),
            bmi: self.bmi.wrapping_sub(prev.bmi),
            vector: self.vector.wrapping_sub(prev.vector),
            wide_calls: self.wide_calls.wrapping_sub(prev.wide_calls),
            declined: self.declined.wrapping_sub(prev.declined),
            ticks: self.ticks.wrapping_sub(prev.ticks),
            code: self.code.wrapping_sub(prev.code),
            pages: self.pages.wrapping_sub(prev.pages),
            regions: self.regions.wrapping_sub(prev.regions),
            region_ticks: self.region_ticks.wrapping_sub(prev.region_ticks),
        }
    }
}

// Use the thread handle as the wakeup source. No detached logger, no
// extension to shutdown. Report zero-progress intervals too.
fn observe_loading<T>(
    main: &JoinHandle<T>,
    presented: impl Fn() -> u64,
    period_ms: u32,
    duration_ms: u32,
    mut report: impl FnMut(u64, u64, Snapshot, Snapshot, &[u64], &[(u32, u64)]),
) {
    let start = std::time::Instant::now();
    let mut from = 0;
    let mut last = Snapshot::read(presented());
    // Discard any sample taken before the first present.
    let _ = THREAD_SAMPLE.take();
    let mut threads = Vec::new();
    let mut previous = last.bmi.wrapping_add(last.vector);
    let mut samples = Vec::new();
    WATCHING.store(true, Relaxed);
    loop {
        let deadline = (from + u64::from(period_ms)).min(u64::from(duration_ms));
        let wait = deadline
            .saturating_sub(start.elapsed().as_millis() as u64)
            .min(50) as u32;
        // SAFETY: the owner keeps the handle alive until the normal join.
        let ended = unsafe { WaitForSingleObject(main.as_raw_handle(), wait) } != WAIT_TIMEOUT;
        let elapsed = start.elapsed().as_millis() as u64;
        if let Some(pair) = THREAD_SAMPLE.take() {
            threads.push(pair);
        }
        let count = bmi::HANDLED
            .load(Relaxed)
            .wrapping_add(HANDLED.load(Relaxed));
        if count != previous {
            let ip = LAST.load(Relaxed);
            if ip != 0 {
                samples.push(ip)
            }
            previous = count;
        }
        if elapsed >= deadline || ended {
            let now = Snapshot::read(presented());
            if elapsed > from {
                report(
                    elapsed,
                    elapsed - from,
                    now,
                    now.since(last),
                    &samples,
                    &threads,
                );
            }
            if ended || elapsed >= u64::from(duration_ms) {
                break;
            }
            from = elapsed;
            last = now;
            threads.clear();
            samples.clear();
        }
    }
    WATCHING.store(false, Relaxed);
}

/// Observe an AVX-only launch and the first five minutes of loading.
/// The JoinHandle remains with the caller, which still joins it normally.
pub fn observe_legacy_startup<T>(main: &JoinHandle<T>, presented: impl Fn() -> u64) {
    if !super::legacy_translation_enabled()
        || std::env::var("JAXE_STALL_S")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            == Some(0)
    {
        return;
    }
    let mut frequency = 0;
    // SAFETY: writes one counter frequency.
    unsafe { QueryPerformanceFrequency(&mut frequency) };
    observe(
        main,
        || presented() != 0,
        &[
            4000, 10000, 20000, 30000, 35000, 40000, 60000, 90000, 120000,
        ],
        |elapsed_ms, stack, samples| {
            let last = LAST.load(Relaxed);
            let last_site = if last == 0 {
                None
            } else {
                Some(crate::locate(last as usize))
            };
            tracing::info!(
                elapsed_ms,
                bmi = bmi::HANDLED.load(Relaxed),
                vector_scalar = HANDLED.load(Relaxed),
                declined = DECLINED.load(Relaxed),
                handler_ms = TICKS.load(Relaxed) as f64 * 1000.0 / frequency.max(1) as f64,
                code_check_ms = CODE_TICKS.load(Relaxed) as f64 * 1000.0 / frequency.max(1) as f64,
                code_page_checks = PAGE_CHECKS.load(Relaxed),
                code_region_checks = REGION_CHECKS.load(Relaxed),
                site_samples = samples.len(),
                frequent_sites = ?frequent_sites(samples),
                ?last_site,
                ?stack,
                "legacy startup: waiting for first present"
            );
        },
    );
    // A quick launch may have no timed samples. Leave enough information
    // to confirm which checks actually ran even in that case.
    if presented() != 0 {
        tracing::info!(
            bmi = bmi::HANDLED.load(Relaxed),
            vector_scalar = HANDLED.load(Relaxed),
            declined = DECLINED.load(Relaxed),
            code_page_checks = PAGE_CHECKS.load(Relaxed),
            code_region_checks = REGION_CHECKS.load(Relaxed),
            code_check_ms = CODE_TICKS.load(Relaxed) as f64 * 1000.0 / frequency.max(1) as f64,
            handler_ms = TICKS.load(Relaxed) as f64 * 1000.0 / frequency.max(1) as f64,
            "legacy startup: observed first present"
        );
        let ms = |ticks: u64| ticks as f64 * 1000.0 / frequency.max(1) as f64;
        observe_loading(
            main,
            presented,
            10_000,
            if super::functions::operands() {
                600_000
            } else {
                300_000
            },
            |since_present_ms, window_ms, total, delta, sites, threads| {
                tracing::info!(since_present_ms, window_ms, presents=total.frames, new_presents=delta.frames,
                 bmi_delta=delta.bmi, vector_scalar_delta=delta.vector, wide_fma_delta=delta.wide_calls,
                 declined_delta=delta.declined, handler_delta_ms=ms(delta.ticks),
                 code_check_delta_ms=ms(delta.code),page_checks=delta.pages,region_checks=delta.regions,
                 region_check_delta_ms=ms(delta.region_ticks),
                 site_samples=sites.len(),frequent_sites=?frequent_sites(sites),
                 thread_samples=threads.len(),thread_sites=?thread_sites(threads),
                 "legacy loading: interval after first present");
            },
        );
    }
}

fn observe<T>(
    main: &JoinHandle<T>,
    presented: impl Fn() -> bool,
    times_ms: &[u32],
    mut report: impl FnMut(u64, Vec<String>, &[u64]),
) {
    let start = std::time::Instant::now();
    let mut samples = Vec::new();
    let mut previous = 0;
    WATCHING.store(true, Relaxed);
    'samples: for &ms in times_ms {
        loop {
            if presented() {
                break 'samples;
            }
            // Stop measuring promptly even when the next sample is far off.
            // A signalled thread or any failure falls through to the real join.
            let wait = ms
                .saturating_sub(start.elapsed().as_millis() as u32)
                .min(50);
            // SAFETY: the owning JoinHandle stays live throughout this call.
            if unsafe { WaitForSingleObject(main.as_raw_handle(), wait) } != WAIT_TIMEOUT {
                break 'samples;
            }
            let checks = PAGE_CHECKS.load(Relaxed) + REGION_CHECKS.load(Relaxed);
            let ip = LAST.load(Relaxed);
            if checks != previous && ip != 0 {
                samples.push(ip);
                previous = checks;
            }
            let elapsed = start.elapsed().as_millis() as u64;
            if elapsed >= u64::from(ms) {
                if !presented() {
                    // SAFETY: query this process only. Leave a debugger in
                    // control of suspending and inspecting its threads.
                    let debugging = unsafe {
                        windows_sys::Win32::System::Diagnostics::Debug::IsDebuggerPresent() != 0
                    };
                    let stack = if debugging {
                        Vec::new()
                    } else {
                        crate::stacks::title_stack(main)
                    };
                    report(elapsed, stack, &samples);
                    samples.clear();
                }
                break;
            }
        }
    }
    WATCHING.store(false, Relaxed);
}

#[cfg(test)]
pub(super) fn check_dispatch(run: impl FnOnce()) {
    // The isolated Windows exception fixture supplies a real set of
    // supported instructions. Confirm it reached the pre-frame counters.
    assert!(!WATCHING.swap(true, Relaxed));
    run();
    WATCHING.store(false, Relaxed);
    let (thread, ip) = THREAD_SAMPLE
        .take()
        .expect("missing Windows dispatch sample");
    // SAFETY: this test invokes all exceptions on its own thread.
    assert_eq!(thread, unsafe { GetCurrentThreadId() });
    assert_ne!(ip, 0);
    assert_ne!(LAST.load(Relaxed), 0);
    assert_ne!(TICKS.load(Relaxed), 0);
    assert_eq!(DECLINED.load(Relaxed), 0);
    let pages = PAGE_CHECKS.load(Relaxed);
    let regions = REGION_CHECKS.load(Relaxed);
    eprintln!("code page checks {pages}, region checks {regions}");
    assert_eq!(pages + regions, 11);
    assert_ne!(CODE_TICKS.load(Relaxed), 0);
    if bmi::page_query_available() {
        assert!(pages > 0);
    } else {
        assert_eq!(pages, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn loading_reports_a_frozen_frame_progress_and_prompt_exit() {
        let (send, receive) = mpsc::channel::<u32>();
        let main = std::thread::spawn(move || receive.recv().unwrap());
        let frames = std::cell::Cell::new(1);
        let mut changes = Vec::new();
        observe_loading(
            &main,
            || frames.get(),
            5,
            1000,
            |_, _, total, delta, _, _| {
                changes.push((total.frames, delta.frames));
                frames.set(6);
                if changes.len() == 2 {
                    send.send(9).unwrap();
                }
            },
        );
        assert!(changes.starts_with(&[(1, 0), (6, 5)]));
        assert_eq!(main.join().unwrap(), 9);
        let first = Snapshot {
            bmi: 10,
            vector: 50,
            ticks: 500,
            region_ticks: 30,
            ..Default::default()
        };
        let next = Snapshot {
            bmi: 12,
            vector: 62,
            ticks: 610,
            region_ticks: 44,
            ..Default::default()
        };
        let diff = next.since(first);
        assert_eq!((diff.bmi, diff.vector, diff.ticks), (2, 12, 110));
        assert_eq!(diff.region_ticks, 14);
    }

    #[test]
    fn one_worker_owns_each_thread_sample_until_consumed() {
        let slot = ThreadSample::default();
        for round in 1..=16u64 {
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| {
                        // SAFETY: no handle is acquired or shared.
                        let tid = unsafe { GetCurrentThreadId() };
                        slot.offer(round << 32 | u64::from(tid));
                    });
                }
            });
            let (tid, pc) = slot.take().unwrap();
            assert_eq!(pc, round << 32 | u64::from(tid));
            assert!(slot.take().is_none());
        }
        let ranks = thread_sites(&[(11, 1), (12, 1), (11, 1), (11, 2)]);
        assert_eq!(ranks[0], (11, crate::locate(1), 2));
        assert_eq!(ranks.len(), 3);
        let many: Vec<_> = (0..60).map(|id| (id, 1)).collect();
        assert_eq!(
            thread_sites(&many).len(),
            if super::super::functions::stream() {
                32
            } else {
                8
            }
        );
    }

    #[test]
    fn frequent_sites_rank_only_the_current_window() {
        assert!(frequent_sites(&[]).is_empty());
        let top = frequent_sites(&[1, 2, 3, 4, 5, 6, 6, 7, 7, 7]);
        assert_eq!(top.len(), 5);
        assert_eq!(top[0], (crate::locate(7), 3));
        assert_eq!(top[1], (crate::locate(6), 2));
    }

    #[test]
    fn slow_start_samples_a_live_thread_and_stops_on_present_or_exit() {
        let (send, receive) = mpsc::channel::<u32>();
        let main = std::thread::spawn(move || receive.recv().unwrap());
        let shown = std::cell::Cell::new(false);
        let mut stacks = vec![];
        observe(
            &main,
            || shown.get(),
            &[1, 2, 3],
            |_, stack, _| {
                stacks.push(stack);
                shown.set(stacks.len() == 2);
            },
        );
        assert!(!WATCHING.load(Relaxed));
        assert_eq!(stacks.len(), 2);
        assert!(
            stacks
                .iter()
                .all(|frames| !frames.is_empty() && frames.len() <= 12)
        );
        observe(
            &main,
            || true,
            &[0],
            |_, _, _| panic!("sampled after present"),
        );
        send.send(42).unwrap();
        observe(
            &main,
            || false,
            &[2000],
            |_, _, _| panic!("sampled after exit"),
        );
        assert_eq!(main.join().unwrap(), 42);
    }
}
