//! The performance panel's CPU rows: how busy the process's threads are.
//!
//! While frames arrive, one low-priority worker lists the process's threads
//! once a second and takes each one's CPU time. A thread's share is its
//! CPU time over the second, in percent of one core. The process's share is of all
//! the logical processors (`GetProcessTimes`). The same samples provide
//! context for hitches even with F1 hidden.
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

/// Last thread to begin submitting, even between submissions.
pub(crate) fn last_submitter() -> Option<u32> {
    let id = SUBMITTER.load(Ordering::Relaxed);
    (id != 0).then_some(id)
}

/// The calling thread sends the host's submissions.
pub(crate) fn submitter_is(thread: u32) {
    if SUBMITTER.load(Ordering::Relaxed) != thread {
        SUBMITTER.store(thread, Ordering::Relaxed);
    }
}

/// Send a tick at the first present and once per second thereafter. Never
/// block a present on a driver, a slow counter provider or a backlog.
pub(crate) fn tick(hitch: Option<Hitch>) {
    if !super::perf::needs_samples()
        && !crate::perflog::on()
        && !tracing::enabled!(tracing::Level::INFO)
        && !crate::mips::pooling()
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
    latest_figures(Clone::clone)
}

/// The strip only needs a number. Avoid cloning thread names for every refresh.
pub(super) fn process_load() -> Option<f32> {
    latest_figures(|f| f.process)
}

fn latest_figures<T>(get: impl FnOnce(&Figures) -> T) -> Option<T> {
    LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(at, ..)| at.elapsed() < Duration::from_secs(3))
        .and_then(|(_, figures, _)| figures.as_ref().map(get))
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
    let log = super::hardware_log();
    if log {
        tracing::info!(
            cpu = super::perf::cpu_name(),
            logical_threads = ?std::thread::available_parallelism().ok(),
            "host processor"
        );
        if !crate::host::on_wine() {
            let (current, maximum) = super::pcie::gpu();
            tracing::info!(pcie_current = %current, pcie_max = %maximum, "host GPU");
        }
    }
    let mut last_window = None;
    let mut last_report = None;
    for hitch in rx {
        // Returning idle pages to Windows can take time. Keep that work
        // off Present and outside the texture registry.
        crate::mips::maintain_read_buffers();
        let at = Instant::now();
        let figures = sampler.sample();
        let snapshot = log
            && (hitch.is_some()
                || last_report.is_none_or(|t| at.duration_since(t) >= Duration::from_secs(5)));
        let mask = if hitch.is_some() || snapshot {
            super::perf::ALL_ITEMS
        } else if matches!(super::perf::state(), super::perf::COMPACT | super::perf::FULL) {
            super::perf::items()
        } else {
            0
        };
        let mut readings = sensors::sample(counters.as_ref(), mask);
        if snapshot || (mask & super::perf::RAM != 0 && super::perf::state() == super::perf::FULL) {
            readings.commit_mib = commit_mib();
        }
        if snapshot {
            last_report = Some(at);
            let window = crate::host::window_sample();
            if window != last_window {
                if let Some(sample) = &window {
                    tracing::info!("presentation window: {sample}");
                }
                last_window = window;
            }
            let line = hardware_sample(figures.as_ref(), &readings);
            tracing::info!(
                foreground = crate::frame::foreground(),
                "hardware sample {line}"
            );
        } else if log {
            // A read stall can begin and end between full hardware reports.
            let mut line = String::new();
            append_drives(&mut line, &readings);
            if !line.is_empty() {
                tracing::info!(
                    foreground = crate::frame::foreground(),
                    "drive sample {line}"
                );
            }
        }
        if let Some(h) = hitch {
            report(h, figures.as_ref(), readings);
        }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((at, figures, readings));
    }
}

fn commit_mib() -> Option<(usize, usize)> {
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = size_of_val(&info) as u32;
    // SAFETY: the sized local output is alive for the call.
    if unsafe { GetPerformanceInfo(&mut info, size) } == 0 {
        return None;
    }
    Some((
        info.CommitTotal.checked_mul(info.PageSize)? >> 20,
        info.CommitLimit.checked_mul(info.PageSize)? >> 20,
    ))
}

// A contemporaneous sample, not the cause of the preceding frame. Keep the
// existing frame-spike and storage-wait lines compatible with log readers.
fn hardware_sample(cpu: Option<&Figures>, s: &Readings) -> String {
    use std::fmt::Write;
    let mut line = String::new();
    let extra = &s.extra;
    if let Some(v) = cpu {
        // The share ZIP redacts the rest of a line starting with a JAXE_ assignment.
        let _ = write!(line, "process_cpu_pct={:.0} ", v.process);
    }
    if let Some(v) = extra.system_load {
        let _ = write!(line, "system_cpu_pct={v:.0} ");
    }
    if let Some(v) = s.cpu_ghz {
        let _ = write!(line, "cpu_est_ghz={v:.2} ");
    }
    if let Some(v) = extra.cpu_limit {
        let _ = write!(line, "cpu_limit_pct={v:.0} ");
    }
    if let Some(v) = extra.cpu_limit_flags {
        let _ = write!(line, "cpu_limit_flags={v:#x} ");
    }
    if let Some(v) = s.cpu_temp {
        let _ = write!(line, "cpu_c={v:.0} ");
    }
    if let Some(v) = s.thermal_limit {
        let _ = write!(line, "hwinfo_thermal_limit={v} ");
    }
    if let Some(v) = s.gpu.ghz {
        let _ = write!(line, "gpu_ghz={v:.2} ");
    }
    if let Some(v) = s.gpu.temp {
        let _ = write!(line, "gpu_c={v:.0} ");
    }
    if s.gpu.rpm > 0 {
        let _ = write!(line, "gpu_fan_rpm={} ", s.gpu.rpm);
    }
    if let Some(v) = s.available {
        let _ = write!(
            line,
            "available_mib={} total_mib={} ",
            v >> 20,
            s.total >> 20
        );
    }
    if let Some(v) = s.resident.or(s.private_commit) {
        let _ = write!(line, "process_private_mib={} ", v >> 20);
    }
    if let Some((used, limit)) = s.commit_mib {
        let _ = write!(line, "commit_mib={used} commit_limit_mib={limit} ");
    }
    if let Some(v) = extra.page_reads {
        let _ = write!(line, "page_reads_per_s={v:.1} ");
    }
    append_drives(&mut line, s);
    line
}

fn append_drives(line: &mut String, s: &Readings) {
    use std::fmt::Write;
    let start = line.len();
    for (role, d) in ["game", "cache"].into_iter().zip(s.drives) {
        if let Some(v) = d.busy_pct {
            let _ = write!(line, "{role}_disk_busy_pct={v:.1} ");
        }
        if let Some(v) = d.mbps {
            let _ = write!(line, "{role}_disk_read_MBps={v:.2} ");
        }
        if let Some(v) = d.ms {
            let _ = write!(line, "{role}_disk_ms_per_read={v:.2} ");
        }
        if let Some(v) = d.queue {
            let _ = write!(line, "{role}_disk_read_queue={v:.2} ");
        }
    }
    if line.len() > start
        && let Some(interval) = s.disk_interval
    {
        let _ = write!(line, "disk_interval_ms={} ", interval.as_millis());
    }
}

#[test]
fn hardware_log_only_includes_a_cpu_temperature_when_available() {
    let mut readings = Readings::default();
    assert!(!hardware_sample(None, &readings).contains("cpu_c="));
    readings.cpu_temp = Some(68.2);
    let line = hardware_sample(None, &readings);
    assert!(line.contains("cpu_c=68 "));
    assert!(!line.contains("gpu_c="));
}

#[test]
fn drive_samples_keep_idle_distinct_from_unknown_and_keep_the_measured_interval() {
    let mut s = Readings {
        disk_interval: Some(Duration::from_millis(2337)),
        ..Default::default()
    };
    assert!(!hardware_sample(None, &s).contains("disk_"));
    s.drives[0].busy_pct = Some(0.0);
    s.drives[1].busy_pct = Some(98.2);
    s.drives[1].ms = Some(28.0);
    s.drives[1].queue = Some(2.5);
    let text = hardware_sample(None, &s);
    assert!(text.contains("game_disk_busy_pct=0.0 "));
    assert!(!text.contains("game_disk_ms_per_read"));
    assert!(text.contains("cache_disk_busy_pct=98.2 "));
    assert!(text.contains("cache_disk_ms_per_read=28.00 cache_disk_read_queue=2.50"));
    assert!(text.contains("disk_interval_ms=2337"));
}

#[test]
fn hardware_sample_separates_process_pressure_from_other_activity() {
    let mut s = Readings::default();
    assert!(hardware_sample(None, &s).is_empty());
    s.commit_mib = Some((24000, 24576));
    s.private_commit = Some(8192 << 20);
    assert!(hardware_sample(None, &s).contains("process_private_mib=8192"));
    s.available = Some(512 << 20);
    s.total = 16384 << 20;
    s.resident = Some(4096 << 20);
    s.extra.page_reads = Some(42.0);
    s.drives[1].ms = Some(2.5);
    let cpu = Figures {
        process: 42.0,
        ..Default::default()
    };
    let text = hardware_sample(Some(&cpu), &s);
    assert!(text.contains("process_cpu_pct=42"));
    assert!(text.contains("process_private_mib=4096"));
    assert!(!text.to_ascii_lowercase().contains("jaxe_"));
    assert!(text.contains("available_mib=512 total_mib=16384"));
    assert!(text.contains("commit_mib=24000 commit_limit_mib=24576"));
    assert!(text.contains("page_reads_per_s=42.0"));
    assert!(text.contains("cache_disk_ms_per_read=2.50"));
    assert!(!text.contains("game_disk") && !text.contains("cpu_c="));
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
        // The strip needs only GetProcessTimes. Keep thread details for logs and charts.
        let threads = if super::perf::state() == super::perf::STRIP
            && !crate::perflog::on()
            && !tracing::enabled!(tracing::Level::INFO)
        {
            Vec::new()
        } else {
            threads()
        };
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

#[test]
fn ram_split_tracks_background_use_without_growing_compact() {
    use super::{Band, Place, SLOTS, perf};

    // Isolate the global HUD mode, language and sensor sample.
    const CHILD: &str = "JAXE_TEST_RAM_PANEL";
    if std::env::var_os(CHILD).is_none() {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CHILD, "1")
            .env("JAXE_HARDWARE_LOG", "0")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success() && log.contains("1 passed"),
            "{log}{}",
            String::from_utf8_lossy(&run.stderr)
        );
        return;
    }

    jaxe_core::i18n::set_language(Some("en"));
    let panel = |mode, mask, available: u64, slot: usize| {
        let reading = Readings {
            available: Some(available << 30),
            total: 32 << 30,
            resident: Some(8 << 30),
            commit_mib: Some((34 << 10, 43 << 10)),
            ..Default::default()
        };
        *LAST.lock().unwrap() = Some((Instant::now(), None, reading));
        perf::set_state(0);
        perf::set_items(mask);
        perf::toggle();
        if mode == perf::COMPACT {
            perf::toggle();
        }
        perf::frame();
        SLOTS[slot].panel.lock().unwrap().as_ref().unwrap().1.clone()
    };
    let corner = Place::Corner as usize;
    let labels = |p: &super::Panel| {
        p.rows
            .iter()
            .flat_map(|r| r.spans.iter().map(|s| s.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let first = panel(perf::FULL, perf::RAM, 14, corner);
    let text = labels(&first);
    assert!(text.contains("Jaxe 8.0 GB") && text.contains("OS + other 10.0 GB"), "{text}");
    assert!(text.contains("Commit 34.0/43.0 GB") && text.contains("9.0 GB left"));
    let meter = |p: &super::Panel| {
        p.rows
            .iter()
            .find_map(|r| match &r.band {
                Band::Meter { parts, .. } => Some(parts.clone()),
                _ => None,
            })
            .unwrap()
    };
    let next = panel(perf::FULL, perf::RAM, 4, corner);
    assert!(labels(&next).contains("OS + other 20.0 GB"));
    assert_eq!(meter(&first)[0].0, u16::MAX / 4);
    assert_eq!(meter(&first)[0], meter(&next)[0]);
    assert!(meter(&first)[1].0 < meter(&next)[1].0);
    let compact = panel(perf::COMPACT, perf::RAM, 4, corner);
    assert_eq!(compact.rows.len(), 1);
    assert!(labels(&compact).contains("Jaxe 8.0 GB") && labels(&compact).contains("4.0 GB"));
    let off = panel(perf::FULL, perf::FPS, 4, corner);
    assert!(!labels(&off).contains("Jaxe") && !labels(&off).contains("Commit"));
    let index = perf::ITEMS
        .iter()
        .position(|&(_, bit, _)| bit == perf::RAM)
        .unwrap();
    perf::set_placement(index, Some([5, 5, 100]));
    let detached = panel(perf::FULL, perf::RAM | perf::FPS, 14, index + 3);
    assert_eq!(labels(&detached), text);

    for (tag, _) in jaxe_core::i18n::languages() {
        jaxe_core::i18n::set_language(Some(tag));
        let part = panel(perf::FULL, perf::RAM, 14, index + 3);
        assert_eq!(part.rows.len(), 4);
        for row in &part.rows {
            if let [a, b] = row.spans.as_slice() {
                let end = |s: &super::Span| s.column as usize + jaxe_core::i18n::display_width(&s.text);
                assert!(end(a) + 2 <= b.column as usize, "{tag} {row:?}");
                assert!(end(b) <= part.columns as usize, "{tag} {row:?}");
            }
        }
    }
}

#[test]
fn full_panel_avoids_guessing_at_the_cap_or_under_mixed_load() {
    use super::{Place, SLOTS, perf};
    use crate::frame;

    // The clock, F1 state and sensor snapshot belong to the whole process.
    const CHILD: &str = "JAXE_TEST_LIMIT_PANEL";
    let Ok(vsync) = std::env::var(CHILD) else {
        for vsync in ["0", "1"] {
            let run = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, vsync)
                .env("JAXE_VSYNC", vsync)
                .env("JAXE_PAUSE_FPS", "60")
                .env("JAXE_LOADING_FPS", "60")
                .env_remove("JAXE_BACKGROUND_FPS")
                .env("JAXE_CONSOLE_SHOWN", "SERIES X")
                .env(
                    "JAXE_GPU_PROFILE_SHOWN",
                    if vsync == "1" { "GTX 16xx" } else { "RX 9000" },
                )
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && log.contains("1 passed"), "{log}");
        }
        return;
    };

    let panel = |cap, gpu, cpu: Option<f32>| {
        frame::ask_cap(Some(cap));
        frame::set_interval(std::ptr::null(), std::ptr::null(), 16_667, 1, 0);
        let mut sample = Figures::default();
        if let Some(percent) = cpu {
            sample.top.push(Busy { id: 1, name: "worker".into(), percent });
        }
        *LAST.lock().unwrap() = Some((Instant::now(), Some(sample), Readings::default()));
        perf::set_state(0);
        perf::set_items(perf::GPU | perf::RENDER);
        perf::toggle();
        perf::second(gpu, 1000.0 / 60.0);
        perf::frame();
        let held = SLOTS[Place::Corner as usize].panel.lock().unwrap();
        let panel = &held.as_ref().unwrap().1;
        panel.rows.iter()
            .flat_map(|r| r.spans.iter().map(|s| s.text.clone()))
            .collect::<Vec<_>>()
    };
    let no_hint = |rows: Vec<String>| {
        assert!(!rows.iter().any(|s| s.contains("limit")), "{rows:?}");
        assert!(rows.iter().any(|s| s == "GPU"));
        assert!(!rows.iter().any(|s| s == "worker"));
    };
    no_hint(panel(60, 70.0, Some(95.0)));
    no_hint(panel(60, 99.0, Some(40.0)));
    no_hint(panel(0, 99.0, Some(95.0)));
    no_hint(panel(0, 99.0, None));
    for (paused, loading) in [(true, false), (false, true)] {
        frame::set_phase(paused, loading);
        no_hint(panel(0, 70.0, Some(95.0)));
    }
    frame::set_phase(false, false);
    let cpu = panel(0, 70.0, Some(95.0));
    let gpu = panel(0, 99.0, Some(40.0));
    let series = if vsync == "1" { "GTX 16xx" } else { "RX 9000" };
    assert!(
        gpu.windows(7).any(|s| {
            s[..5] == ["PROFILE", "SERIES X", "GPU PROFILE", series, "GPU DRIVER"]
                && matches!(s[5].as_str(), "DX12 (native)" | "RADV (experimental)" | "vkd3d-proton")
                && s[6] == "RT"
        })
    );
    assert!(gpu.iter().any(|s| s == "~16.5 ms"));
    if vsync == "1" {
        no_hint(cpu);
        no_hint(gpu);
    } else {
        assert!(cpu.iter().any(|s| s == "Likely CPU limit"));
        assert!(gpu.iter().any(|s| s == "Likely GPU limit"));
    }
}

#[cfg(test)]
#[test]
#[ignore = "Windows integration check with actual storage and performance counters"]
fn local_hardware_report() {
    use super::{Place, SLOTS, perf};
    // Use child processes to give each setting a clean logger and OnceLocks.
    const CHILD: &str = "JAXE_TEST_HARDWARE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        jaxe_core::logging::init();
        let same = std::env::current_dir().unwrap();
        super::probe_drives(&same, &same);
        // With logging on, leave the panel hidden throughout collection.
        // With logging off, only the full HUD requests the drive load.
        perf::set_state(0);
        perf::set_items(perf::DRIVES);
        if !super::hardware_log() {
            perf::toggle();
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let sampler = std::thread::spawn(move || run(rx));
        tx.send(None).unwrap();
        let start = Instant::now();
        while LAST.lock().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "no initial sample"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_secs(1));
        tx.send(None).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let busy = readings().drives[0].busy_pct.unwrap();
        assert_eq!(readings().drives[1].busy_pct, Some(busy));
        if perf::state() == 0 {
            perf::toggle();
        }
        perf::frame();
        {
            let held = SLOTS[Place::Corner as usize].panel.lock().unwrap();
            let rows = &held.as_ref().unwrap().1.rows;
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].spans[0].text,
                jaxe_core::i18n::text("perf.disk_shared")
            );
            assert_eq!(rows[0].spans.last().unwrap().text, format!("{busy:.0}%"));
        }
        perf::set_state(0);
        tx.send(Some(Hitch {
            frame: 99,
            interval_us: 200_000,
            median_us: 16000,
            gpu_wait_us: 0,
            pipeline_max_us: 0,
        }))
        .unwrap();
        if !super::hardware_log() {
            perf::set_items(perf::RAM);
            perf::set_state(perf::FULL);
            tx.send(None).unwrap();
        }
        drop(tx);
        sampler.join().unwrap();
        if !super::hardware_log() {
            let s = readings();
            assert!(s.available.is_some() && s.total > 0);
            assert!(s.resident.or(s.private_commit).is_some());
            assert!(s.commit_mib.is_some_and(|(used, limit)| used > 0 && limit > 0));
            perf::frame();
            let held = SLOTS[Place::Corner as usize].panel.lock().unwrap();
            let rows = &held.as_ref().unwrap().1.rows;
            let commit = jaxe_core::i18n::text("perf.commit");
            assert!(rows.iter().flat_map(|r| &r.spans).any(|s| s.text.starts_with(commit)));
        }
        jaxe_core::logging::flush();
        return;
    }
    for enabled in [false, true] {
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                "overlay::threads::local_hardware_report",
            ])
            .env(CHILD, "1")
            .env("JAXE_HARDWARE_LOG", if enabled { "1" } else { "0" })
            .env("JAXE_LOG", "info")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{err}");
        assert!(err.contains("frame spike"));
        for field in [
            "hardware sample",
            "drive sample",
            "host processor",
            "host GPU pcie_current=",
            "pcie_max=",
            "storage device",
            "same_disk_as_game",
            "model=",
            "commit_limit_mib=",
            "game_disk_read_MBps=",
            "cache_disk_read_MBps=",
            "game_disk_busy_pct=",
            "cache_disk_busy_pct=",
            "disk_interval_ms=",
        ] {
            assert_eq!(
                err.contains(field),
                enabled,
                "unexpected presence of {field}"
            );
        }
        if enabled {
            let mut gpu = err
                .lines()
                .filter(|line| line.contains("host GPU pcie_current="));
            let line = gpu.next().unwrap();
            assert!(line.contains(" pcie_max=") && gpu.next().is_none());
            eprintln!("{line}");
        }
        for kind in ["hardware sample", "drive sample"] {
            assert_eq!(
                err.lines()
                    .any(|line| line.contains(kind) && line.contains("game_disk_busy_pct=")),
                enabled
            );
        }
        for line in err.lines().filter(|l| {
            l.contains("hardware sample")
                || l.contains("drive sample")
                || l.contains("storage device")
                || l.contains("host GPU pcie_current=")
        }) {
            for forbidden in [
                "SerialNumber",
                "PhysicalDrive",
                "Volume{",
                r":\",
                "thread name",
                "InstanceId",
            ] {
                assert!(!line.contains(forbidden));
            }
        }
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
