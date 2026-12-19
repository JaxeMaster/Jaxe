//! The performance panel's CPU rows: how busy the process's threads are.
//!
//! While frames arrive, one low-priority worker lists the process's threads
//! once a second and takes each one's CPU time. A thread's share is its
//! CPU time over the second, in percent of one core. The process's share is of all
//! the logical processors (`GetProcessTimes`). The same samples provide
//! context for hitches even with F9 hidden.
//!
//! Threads are named as they were named (`SetThreadDescription`); the
//! thread that sends the host's submissions (`crate::host`) is named for
//! that, and one with no name by its id, as the log names threads.

use super::sensors::{self, Readings};
use crate::host::hitches::Hitch;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

/// The threads the panel names, busiest first.
pub(super) const SHOWN: usize = 3;

/// One thread's share of the last second.
#[derive(Clone)]
pub(crate) struct Busy {
    pub(crate) id: u32,
    pub(crate) name: String,
    /// Percent of one core.
    pub(crate) percent: f32,
}

/// The last second's figures.
#[derive(Clone, Default)]
pub(crate) struct Figures {
    /// The process: percent of all logical processors.
    pub(crate) process: f32,
    /// The busiest threads, busiest first.
    pub(crate) top: Vec<Busy>,
    /// The submitting thread ([`SUBMITTER`]), if known.
    pub(crate) submitter: Option<Busy>,
}

static LAST: Mutex<Option<(Instant, Option<Figures>, Readings)>> = Mutex::new(None);

/// The thread that sends the host's submissions (`crate::host`), 0 before
/// the first.
static SUBMITTER: AtomicU32 = AtomicU32::new(0);

/// The calling thread sends the host's submissions.
pub(crate) fn submitter_is(thread: u32) {
    if SUBMITTER.load(Ordering::Relaxed) != thread {
        SUBMITTER.store(thread, Ordering::Relaxed);
    }
}

/// Send a tick at the first present and once per second thereafter. Never
/// block a present on a driver, a slow counter provider or a backlog.
pub(crate) fn tick(hitch: Option<Hitch>) {
    if !matches!(super::perf::state(), 1 | 2)
        && !crate::perflog::on()
        && !tracing::enabled!(tracing::Level::INFO)
    {
        return;
    }
    static TICKS: OnceLock<Option<mpsc::SyncSender<Option<Hitch>>>> = OnceLock::new();
    if let Some(tx) = TICKS.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("jaxe-performance".into())
            .spawn(move || run(rx))
            .ok()
            .map(|_| tx)
    }) {
        let _ = tx.try_send(hitch);
    }
}

pub(crate) fn figures() -> Option<Figures> {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(at, ..)| at.elapsed() < Duration::from_secs(3))
        .and_then(|(_, figures, _)| figures.clone())
}

pub(super) fn readings() -> Readings {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(at, ..)| at.elapsed() < Duration::from_secs(3))
        .map(|(_, _, readings)| *readings)
        .unwrap_or_default()
}

fn run(rx: mpsc::Receiver<Option<Hitch>>) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: lower only this worker's priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let mut sampler = Sampler::default();
    let counters = sensors::Counters::open();
    for hitch in rx {
        let at = Instant::now();
        let figures = sampler.sample();
        let mask = if hitch.is_some() {
            super::perf::ALL_ITEMS
        } else if matches!(super::perf::state(), 1 | 2) {
            super::perf::items()
        } else {
            0
        };
        let readings = sensors::sample(counters.as_ref(), mask);
        if let Some(h) = hitch {
            report(h, figures.as_ref(), readings);
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, figures, readings));
    }
}

fn report(h: Hitch, cpu: Option<&Figures>, s: Readings) {
    use std::fmt::Write;
    let mut context = String::new();
    if let Some(cpu) = cpu {
        let _ = write!(context, " CPU {:.0}%", cpu.process);
        if let Some(top) = cpu.top.first() {
            let _ = write!(context, " busiest {:?} {:.0}%", top.name, top.percent);
        }
    }
    if let Some(ghz) = s.cpu_ghz {
        let _ = write!(context, " CPU {ghz:.2} GHz");
    }
    if let Some(temp) = s.cpu_temp {
        let _ = write!(context, " CPU {temp:.0} C");
    }
    if let Some(ghz) = s.gpu.ghz {
        let _ = write!(context, " GPU {ghz:.2} GHz");
    }
    if let Some(temp) = s.gpu.temp {
        let _ = write!(context, " GPU {temp:.0} C");
    }
    if let Some(ram) = s.available {
        let _ = write!(context, " available RAM {} MiB", ram >> 20);
    }
    if let Some([local, _]) = s.vram {
        let _ = write!(context, " VRAM {}/{} MiB", local[1] >> 20, local[0] >> 20);
    }
    if let Some(reads) = s.disk_read_mbps {
        let _ = write!(context, " system disk reads {reads:.1} MB/s");
        if reads > 0.0
            && let Some(ms) = s.disk_read_ms
        {
            let _ = write!(context, " {ms:.1} ms/read");
        }
    }
    tracing::info!(
        frame = h.frame,
        "frame spike {:.1} ms (recent median {:.1} ms), GPU waits {:.1} ms, longest pipeline wait {:.1} ms. Nearby sample{context}",
        f64::from(h.interval_us) / 1000.0,
        f64::from(h.median_us) / 1000.0,
        h.gpu_wait_us as f64 / 1000.0,
        h.pipeline_max_us as f64 / 1000.0,
    );
}

#[derive(Default)]
struct Sampler {
    /// Each thread's CPU time (100 ns units) at the last sample.
    times: HashMap<u32, u64>,
    process: u64,
    at: Option<Instant>,
}

impl Sampler {
    /// The figures since the last sample (`None` at the first).
    fn sample(&mut self) -> Option<Figures> {
        let now = Instant::now();
        let threads = threads();
        let process = process_time();
        let before = std::mem::replace(&mut self.times, threads.iter().copied().collect());
        let process_before = std::mem::replace(&mut self.process, process);
        let at = self.at.replace(now)?;
        let wall = now.duration_since(at).as_nanos() as f64 / 100.0;
        if wall <= 0.0 {
            return None;
        }
        let percent = |used: u64| (used as f64 / wall * 100.0) as f32;
        let mut busy: Vec<(u32, f32)> = threads
            .iter()
            .filter_map(|&(id, time)| {
                before
                    .get(&id)
                    // Windows accounts CPU time in ticks. Rounding can put a
                    // busy thread slightly above its wall time for a sample.
                    .map(|&was| (id, percent(time.saturating_sub(was)).min(100.0)))
            })
            .collect();
        busy.sort_by(|a, b| b.1.total_cmp(&a.1));
        let submitter_id = SUBMITTER.load(Ordering::Relaxed);
        let named = |(id, percent): (u32, f32)| Busy {
            id,
            name: label(id, submitter_id),
            percent,
        };
        let top: Vec<Busy> = busy.iter().take(SHOWN).map(|&b| named(b)).collect();
        let submitter = (submitter_id != 0)
            .then(|| busy.iter().find(|b| b.0 == submitter_id).map(|&b| named(b)))
            .flatten();
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        Some(Figures {
            process: (percent(process.saturating_sub(process_before)) / processors).min(100.0),
            top,
            submitter,
        })
    }
}

/// How the panel names a thread.
fn label(id: u32, submitter: u32) -> String {
    if id == submitter {
        return "jaxe submit".to_owned();
    }
    let name = name_of(id);
    if name.trim().is_empty() {
        format!("thread {id}")
    } else {
        name
    }
}

/// The process's threads and each one's CPU time (kernel and user, 100 ns
/// units).
pub(crate) fn threads() -> Vec<(u32, u64)> {
    if !crate::host::on_wine()
        && let Some(times) = process_threads()
    {
        return times;
    }
    // The fallback walks every thread on the PC. Keep it opt-in as before.
    if super::perf::with_cpu() || crate::perflog::on() {
        return toolhelp_threads();
    }
    Vec::new()
}

/// Request only basic thread records from our own process. No contexts,
/// handle table or virtual address space snapshot.
fn process_threads() -> Option<Vec<(u32, u64)>> {
    use windows_sys::Win32::System::Diagnostics::ProcessSnapshotting::{
        PSS_CAPTURE_THREADS, PSS_THREAD_ENTRY, PSS_WALK_THREADS, PssCaptureSnapshot,
        PssFreeSnapshot, PssWalkMarkerCreate, PssWalkMarkerFree, PssWalkSnapshot,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut snapshot = std::ptr::null_mut();
    let mut marker = std::ptr::null_mut();
    let mut out = Vec::with_capacity(256);
    // SAFETY: handles are local to this poll. Each successful capture and
    // walk marker is freed before returning. No pointers in the records escape.
    unsafe {
        let process = GetCurrentProcess();
        if PssCaptureSnapshot(process, PSS_CAPTURE_THREADS, 0, &mut snapshot) != 0 {
            return None;
        }
        if PssWalkMarkerCreate(std::ptr::null(), &mut marker) == 0 {
            let mut entry = PSS_THREAD_ENTRY::default();
            while PssWalkSnapshot(
                snapshot,
                PSS_WALK_THREADS,
                marker,
                (&raw mut entry).cast(),
                size_of_val(&entry) as u32,
            ) == 0
            {
                out.push((
                    entry.ThreadId,
                    ticks(entry.KernelTime) + ticks(entry.UserTime),
                ));
            }
            PssWalkMarkerFree(marker);
        }
        PssFreeSnapshot(process, snapshot);
    }
    (!out.is_empty()).then_some(out)
}

fn toolhelp_threads() -> Vec<(u32, u64)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    let mut out = Vec::with_capacity(256);
    // SAFETY: a snapshot and handles opened and closed here; the entry is
    // sized as the calls ask.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let me = GetCurrentProcessId();
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == me {
                let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, entry.th32ThreadID);
                if !handle.is_null() {
                    if let Some(time) = thread_time(handle) {
                        out.push((entry.th32ThreadID, time));
                    }
                    CloseHandle(handle);
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    out
}

/// A thread's CPU time, kernel and user, in 100 ns units.
///
/// # Safety
/// `handle` is a thread handle with query access.
unsafe fn thread_time(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetThreadTimes;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the caller's handle; four times written.
    (unsafe { GetThreadTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0)
        .then(|| ticks(kernel) + ticks(user))
}

/// The process's CPU time, kernel and user, in 100 ns units.
fn process_time() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the process's own pseudo handle; four times written.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } != 0;
    if ok { ticks(kernel) + ticks(user) } else { 0 }
}

fn ticks(t: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// The name a thread was given (`SetThreadDescription`), if any.
pub(crate) fn name_of(thread: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: a handle opened and closed here; the description is the
    // system's string, freed with `LocalFree`.
    unsafe {
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread);
        if handle.is_null() {
            return String::new();
        }
        let mut text: *mut u16 = std::ptr::null_mut();
        let mut name = String::new();
        if GetThreadDescription(handle, &mut text) >= 0 && !text.is_null() {
            let mut n = 0;
            while n < 256 && *text.add(n) != 0 {
                n += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            windows_sys::Win32::Foundation::LocalFree(text.cast());
        }
        CloseHandle(handle);
        name
    }
}

#[cfg(test)]
#[test]
#[ignore = "manual timing of the Windows sampler with a simulated hitch"]
fn local_hitch() {
    jaxe_core::logging::init();
    let mut sampler = Sampler::default();
    let counters = sensors::Counters::open();
    assert!(process_threads().is_some());
    let _ = sampler.sample();
    std::thread::sleep(Duration::from_secs(1));
    let now = Instant::now();
    for _ in 0..10 {
        let _ = sampler.sample();
    }
    eprintln!("Thread sampler time per tick {:?}", now.elapsed() / 10);
    let now = Instant::now();
    for _ in 0..10 {
        let _ = sensors::sample(counters.as_ref(), 0);
    }
    eprintln!("Counter time per tick {:?}", now.elapsed() / 10);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        std::hint::spin_loop();
    }
    let figures = sampler.sample().unwrap();
    // SAFETY: reads the test thread's own id.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    assert!(
        figures
            .top
            .iter()
            .any(|b| b.id == id && (30.0..=100.0).contains(&b.percent))
    );
    report(
        Hitch {
            frame: 100,
            interval_us: 187_000,
            median_us: 16_600,
            gpu_wait_us: 12_000,
            pipeline_max_us: 148_000,
        },
        Some(&figures),
        sensors::sample(counters.as_ref(), super::perf::ALL_ITEMS),
    );
}
