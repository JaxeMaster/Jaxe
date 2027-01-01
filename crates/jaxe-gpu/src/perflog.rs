//! The performance log: one CSV row a second, `logs\perf-<local time>.csv`
//! (launcher benchmarks append their unique run ID before the extension)
//! under the working folder (the launcher's install folder), for benches
//! and for finding what holds a frame up. Off unless `JAXE_PERF_LOG` is `1`
//! or `on`. The last column contains the individual present intervals in
//! microseconds, in presentation order, separated by spaces. This preserves
//! the tail across a lap without averaging percentiles of one-second bins.
//!
//! A row: the second's frames (rate, average and percentiles of the times
//! between presents), the host's share of a frame (preparing submissions,
//! waiting for the GPU, copies), draws, the CPU (the process's share of
//! every core, the three busiest threads and the submitting thread, each in
//! percent of one core: `crate::overlay::threads`), memory (the process's
//! private memory resident and committed, the PC's free memory, the card's
//! memory used and budgeted, the PC memory the card uses), pipelines being
//! made, shader cache hits and misses so far, and `mark`: how many marks
//! were dropped so far (Ctrl+F1, [`mark`]), so that a bench run can say
//! where it began. CPU columns are empty when a reading is unavailable.
//!
//! Rows are written whole and flushed, so a run that ends in a crash keeps
//! every second before it.

use std::io::Write;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// Whether the log is on: only in a build with the `bench` feature, and there
/// only with `JAXE_PERF_LOG=1`. Without the feature every call here is gone.
pub(crate) fn on() -> bool {
    if !cfg!(feature = "bench") {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("JAXE_PERF_LOG")
            .and_then(|v| v.to_str().map(|v| v.trim().to_owned()))
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
    })
}

static MARKS: AtomicU32 = AtomicU32::new(0);
static CATEGORY: AtomicU32 = AtomicU32::new(0);

/// Stable log names. The F10 HUD page translates these for display only.
pub const CATEGORIES: [&str; 6] = [
    "general",
    "visual",
    "audio",
    "stutter",
    "input",
    "streaming",
];

pub fn category() -> usize {
    CATEGORY.load(Ordering::Relaxed) as usize
}

pub fn set_category(index: usize) {
    if index < CATEGORIES.len() {
        CATEGORY.store(index as u32, Ordering::Relaxed);
    }
}

/// Ctrl+F1 also works without a bench log. Read the existing counters without
/// resetting the frame meter or waiting on the presenting thread.
pub fn mark() {
    let n = MARKS.fetch_add(1, Ordering::Relaxed) + 1;
    let (errors, warnings) = jaxe_core::logging::counts();
    tracing::info!(
        mark = n,
        frame = crate::frame::current(),
        pipelines_pending = crate::pipeline::making(),
        dropped_since_reset = crate::draw::dropped_now(),
        shader_misses = crate::shader_cache::counts().1,
        errors,
        warnings,
        category = %CATEGORIES[category()],
        "perf log: mark"
    );
}

/// The marks dropped so far (the performance panel shows the count).
pub(crate) fn marks() -> u32 {
    MARKS.load(Ordering::Relaxed)
}

/// What the host's second counted (`crate::host`'s frame line): per frame.
pub(crate) struct Second<'a> {
    pub(crate) intervals: &'a [u32],
    pub(crate) fps: f64,
    pub(crate) ms: f64,
    pub(crate) preparing: f64,
    pub(crate) gpu_wait: f64,
    pub(crate) copy_ms: f64,
    pub(crate) copy_mb: f64,
    pub(crate) back_ms: f64,
    pub(crate) back_mb: f64,
    pub(crate) draws: f64,
    pub(crate) dropped: f64,
    pub(crate) indirect: f64,
}

/// The card's clock of the second (`crate::host`'s `card_clock_line`), per
/// frame in ms: the card's busy share by it (percent); how long the card had
/// nothing of ours queued; of that, while the submitting thread was working
/// (the card idle behind jaxe; the rest: idle until the title submits); the
/// submitting thread standing for the card; both queues with work; each
/// queue standing at a wait for the other.
#[derive(Clone, Copy, Default)]
pub(crate) struct Card {
    pub(crate) busy: f64,
    pub(crate) idle: f64,
    pub(crate) behind: f64,
    pub(crate) stood: f64,
    pub(crate) both: f64,
    pub(crate) graphics: f64,
    pub(crate) compute: f64,
}

static CARD: Mutex<Option<Card>> = Mutex::new(None);

/// The card's clock of the second just counted, for its row.
pub(crate) fn card(c: Card) {
    if on() {
        *CARD.lock().unwrap_or_else(|e| e.into_inner()) = Some(c);
    }
}

const HEADER: &str = "unix_ms,seconds,mark,fps,frame_ms,present_p50_ms,present_p95_ms,present_p99_ms,present_max_ms,\
preparing_ms,gpu_wait_ms,copy_ms,copy_mb,copyback_ms,copyback_mb,draws,dropped,indirect,\
process_cpu_pct,thread1,thread1_pct,thread2,thread2_pct,thread3,thread3_pct,submit_pct,\
ram_private_mb,ram_commit_mb,pc_free_mb,vram_used_mb,vram_budget_mb,shared_used_mb,\
pipelines_making,shader_cache_hits,shader_cache_misses,\
card_busy_pct,card_idle_ms,card_idle_behind_jaxe_ms,card_idle_title_ms,submit_stood_ms,card_both_queues_ms,\
graphics_waits_compute_ms,compute_waits_graphics_ms,present_us,working_set_mb,window_foreground";

struct Log {
    out: std::io::BufWriter<std::fs::File>,
    started: std::time::Instant,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

// Preserve the distinction between an idle process and a missing or expired
// snapshot. A real sample can also have fewer than three named threads.
fn cpu_fields(threads: Option<&crate::overlay::threads::Figures>) -> String {
    use std::fmt::Write as _;
    let mut fields = String::new();
    if let Some(f) = threads {
        write!(fields, "{:.1}", f.process).unwrap();
    }
    for i in 0..3 {
        if let Some(t) = threads.and_then(|f| f.top.get(i)) {
            write!(fields, ",{},{:.1}", t.name.replace(',', ";"), t.percent).unwrap();
        } else {
            fields.push_str(",,");
        }
    }
    fields.push(',');
    if let Some(t) = threads.and_then(|f| f.submitter.as_ref()) {
        write!(fields, "{:.1}", t.percent).unwrap();
    }
    fields
}

#[test]
fn missing_cpu_fields_are_empty_and_recorded_zero_is_numeric() {
    use crate::overlay::threads::{Busy, Figures};
    assert_eq!(cpu_fields(None), ",,,,,,,");
    let mut f = Figures::default();
    assert_eq!(cpu_fields(Some(&f)), "0.0,,,,,,,");
    f.process = 42.0;
    f.top.push(Busy {
        id: 1,
        name: "draw,worker".into(),
        percent: 63.5,
    });
    f.submitter = Some(f.top[0].clone());
    assert_eq!(cpu_fields(Some(&f)), "42.0,draw;worker,63.5,,,,,63.5");
}

/// Writes the second's row (from the presenting thread, once a second).
pub(crate) fn second(s: &Second<'_>) {
    if !on() {
        return;
    }
    let mut times = s.intervals.to_vec();
    times.sort_unstable();
    let at = |q: f64| {
        times
            .get(((times.len().max(1) - 1) as f64 * q).round() as usize)
            .map_or(0.0, |&t| f64::from(t) / 1000.0)
    };
    let cpu = cpu_fields(crate::overlay::threads::figures().as_ref());
    let private = crate::host::private_resident();
    let (commit, working_set) = process_memory();
    let card = crate::host::host()
        .and_then(|h| h.video_memory())
        .unwrap_or_default();
    let (hits, misses) = crate::shader_cache::counts();
    let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.is_none() {
        *log = open();
    }
    let Some(log) = log.as_mut() else { return };
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let c = CARD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    // Preserve unavailable clock fields as NaN. f64::max alone would
    // silently turn an unavailable title idle time into a measured zero.
    let title_idle = if c.idle.is_finite() && c.behind.is_finite() {
        (c.idle - c.behind).max(0.0)
    } else {
        f64::NAN
    };
    let clock = format!(
        ",{:.1},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2}",
        c.busy,
        c.idle,
        c.behind,
        title_idle,
        c.stood,
        c.both,
        c.graphics,
        c.compute
    );
    let mut row = format!(
        "{unix_ms},{:.1},{},{:.1},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.0},{:.1},{:.1},\
         {cpu},{:.0},{:.0},{:.0},{:.0},{:.0},{:.0},{},{hits},{misses}{clock},",
        log.started.elapsed().as_secs_f64(),
        MARKS.load(Ordering::Relaxed),
        s.fps,
        s.ms,
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        s.preparing,
        s.gpu_wait,
        s.copy_ms,
        s.copy_mb,
        s.back_ms,
        s.back_mb,
        s.draws,
        s.dropped,
        s.indirect,
        mb(private),
        mb(commit),
        mb(pc_free()),
        mb(card[1]),
        mb(card[0]),
        mb(card[3]),
        crate::pipeline::making(),
    );
    use std::fmt::Write as _;
    for (i, us) in s.intervals.iter().enumerate() {
        if i != 0 {
            row.push(' ');
        }
        write!(row, "{us}").unwrap();
    }
    write!(row, ",{:.0}", mb(working_set)).unwrap();
    row.push(',');
    if let Some(active) = crate::host::window_foreground() {
        row.push(if active { '1' } else { '0' });
    }
    row.push('\n');
    if log
        .out
        .write_all(row.as_bytes())
        .and_then(|()| log.out.flush())
        .is_err()
    {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("perf log: a row could not be written"));
    }
}

/// The log's file, its header written; `None` (said once) if it cannot be
/// made.
fn open() -> Option<Log> {
    let folder = std::path::Path::new("logs");
    let drive = std::env::var_os("JAXE_DRIVE_DIR").map(std::path::PathBuf::from);
    open_in(folder, drive.as_deref())
}

// Only use a launcher-generated leaf name, never a caller-supplied path.
// Manual drives and Play keep the ordinary timestamped log.
fn launcher_run(dir: &std::path::Path) -> Option<&str> {
    let run = dir.file_name()?.to_str()?.strip_prefix("bench-")?;
    let mut parts = run.split('-');
    let (date, time, id) = (parts.next()?, parts.next()?, parts.next()?);
    (parts.next().is_none()
        && date.len() == 8
        && time.len() == 6
        && date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit())
        && id.len() == 32
        && id.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(run)
}

fn open_in(folder: &std::path::Path, drive: Option<&std::path::Path>) -> Option<Log> {
    let (path, file) = if let Some(run) = drive.and_then(launcher_run) {
        let path = folder.join(format!("perf-{run}.csv"));
        let file = std::fs::File::create_new(&path);
        (path, file)
    } else {
        let path = if folder.is_dir() {
            folder.join(file_name())
        } else {
            std::path::PathBuf::from(file_name())
        };
        let file = std::fs::File::create(&path);
        (path, file)
    };
    let made = file.and_then(|file| {
        let mut out = std::io::BufWriter::new(file);
        writeln!(out, "{HEADER}")?;
        out.flush()?;
        Ok(out)
    });
    match made {
        Ok(out) => {
            tracing::info!(path = %path.display(), "perf log: a row a second (JAXE_PERF_LOG=1 turned it on; Ctrl+F1 drops a mark)");
            Some(Log {
                out,
                started: std::time::Instant::now(),
            })
        }
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "perf log: cannot be written");
            None
        }
    }
}

#[test]
fn launcher_benchmarks_in_the_same_second_get_distinct_logs() {
    let folder = std::env::temp_dir().join(format!("jaxe-perflog-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    for id in [1, 2] {
        let run = format!("20261229-010203-{id:032x}");
        let drive = folder.join(format!("bench-{run}"));
        let path = folder.join(format!("perf-{run}.csv"));
        drop(open_in(&folder, Some(&drive)).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), HEADER);
        std::fs::write(&path, "prior data").unwrap();
        assert!(open_in(&folder, Some(&drive)).is_none());
        assert_eq!(std::fs::read(&path).unwrap(), b"prior data");
    }
    let manual = folder.join("bench-20261229-010203");
    assert!(launcher_run(&manual).is_none());
    drop(open_in(&folder, Some(&manual)).unwrap());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
    std::fs::remove_dir_all(folder).unwrap();
}

/// `perf-<yyyyMMdd-HHmmss>.csv`, in local time, as the launcher names its logs.
fn file_name() -> String {
    let mut t = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: fills the structure.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!(
        "perf-{:04}{:02}{:02}-{:02}{:02}{:02}.csv",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// The process's committed private bytes.
pub(crate) fn commit_bytes() -> u64 {
    process_memory().0
}

fn process_memory() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0;
    if ok {
        (c.PagefileUsage as u64, c.WorkingSetSize as u64)
    } else {
        (0, 0)
    }
}

/// The PC's physical memory free.
fn pc_free() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a sized structure.
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
    if ok { m.ullAvailPhys } else { 0 }
}
