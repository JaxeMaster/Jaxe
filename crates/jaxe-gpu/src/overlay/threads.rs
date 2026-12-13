//! The performance panel's CPU rows: how busy the process's threads are.
//!
//! While the panel shows, a thread of its own lists the process's threads
//! once a second (`CreateToolhelp32Snapshot`) and takes each one's CPU time
//! (`GetThreadTimes`). A thread's share is its CPU time over the second, in
//! percent of one core: 100 % is a thread that never waited, the limit of a
//! thread that holds the frame up on its own. The process's share is of all
//! the logical processors (`GetProcessTimes`). Nothing runs on the title's
//! or the layer's threads, and nothing runs while the panel is hidden.
//!
//! Threads are named as they were named (`SetThreadDescription`); the
//! thread that sends the host's submissions (`crate::host`) is named for
//! that, and one with no name by its id, as the log names threads.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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

static LAST: Mutex<Option<Figures>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The thread that sends the host's submissions (`crate::host`), 0 before
/// the first.
static SUBMITTER: AtomicU32 = AtomicU32::new(0);

/// The calling thread sends the host's submissions.
pub(crate) fn submitter_is(thread: u32) {
    if SUBMITTER.load(Ordering::Relaxed) != thread {
        SUBMITTER.store(thread, Ordering::Relaxed);
    }
}

/// The last second's figures, `None` before the first second is counted.
/// Starts the sampling thread if it is not running (the panel shows).
pub(crate) fn figures(shown: fn() -> bool) -> Option<Figures> {
    if RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let spawned = std::thread::Builder::new()
            .name("jaxe-f3-threads".into())
            .spawn(move || run(shown));
        if spawned.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Samples once a second while the panel shows, then ends.
fn run(shown: fn() -> bool) {
    let mut sampler = Sampler::default();
    loop {
        while shown() {
            let figures = sampler.sample();
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = figures;
            std::thread::sleep(Duration::from_secs(1));
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
        RUNNING.store(false, Ordering::Release);
        // Shown again between the last look and the store above: no one
        // else starts a thread unless this one takes the flag back.
        if !shown()
            || RUNNING
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return;
        }
        sampler = Sampler::default();
    }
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
                    .map(|&was| (id, percent(time.saturating_sub(was))))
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
            process: percent(process.saturating_sub(process_before)) / processors,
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
fn threads() -> Vec<(u32, u64)> {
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
fn name_of(thread: u32) -> String {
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
