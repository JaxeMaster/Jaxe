//! Frame diagnostics shared by presentation, the watchdog and pipeline workers.
use std::sync::{
    OnceLock,
    atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
};
use std::time::Instant;

static LAST: AtomicU64 = AtomicU64::new(0);
#[repr(u32)]
#[derive(Clone, Copy)]
pub(crate) enum Op {
    Draw = 1,
    Dispatch,
    Indirect,
    Barrier,
    RayBuild,
    Present,
    Close,
    Reset,
}

const OPS: [&str; 9] = [
    "none",
    "draw",
    "dispatch",
    "indirect",
    "barrier",
    "ray-build",
    "present",
    "close",
    "reset",
];

#[inline]
pub(crate) fn note(op: Op) {
    thread_local! {
        // SAFETY: the calling thread exists, and its ID stays fixed.
        static THREAD: u64 = u64::from(unsafe {
            windows_sys::Win32::System::Threading::GetCurrentThreadId()
        }) << 32;
    }
    let entry = THREAD.with(|thread| *thread | u64::from(op as u32));
    if LAST.load(Relaxed) != entry {
        LAST.store(entry, Relaxed);
    }
}

static WORK: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
// One writer per compiler slot. Pack the worker-local job sequence
// and phase together so a watchdog never needs to take the compiler lock.
// No shader names or application data are kept in the snapshot.
static JOBS: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];

pub(crate) struct Worker {
    index: usize,
    phase: usize,
    sequence: u64,
}

impl Worker {
    pub fn new(index: usize) -> Self {
        WORK[0].fetch_add(1, Relaxed);
        Self { index, phase: 0, sequence: 0 }
    }

    pub fn set(&mut self, phase: usize) {
        if self.phase == phase {
            return;
        }
        WORK[self.phase].fetch_sub(1, Relaxed);
        if self.phase == 0 {
            self.sequence = self.sequence.wrapping_add(1);
        }
        self.phase = phase;
        if let Some(slot) = JOBS.get(self.index) {
            slot.store((self.sequence << 2) | phase as u64, Relaxed);
        }
        WORK[phase].fetch_add(1, Relaxed);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(slot) = JOBS.get(self.index) {
            slot.store(0, Relaxed);
        }
        WORK[self.phase].fetch_sub(1, Relaxed);
    }
}
pub(crate) fn snapshot() -> String {
    use std::fmt::Write;
    let op = LAST.load(Relaxed);
    let [waiting, translation, creation] = std::array::from_fn(|i| WORK[i].load(Relaxed));
    let mut report = format!(
        "last graphics operation {} thread {}. Compiler workers waiting {waiting}, translating {translation}, creating {creation}",
        OPS[(op as u32) as usize],
        op >> 32
    );
    for (index, slot) in JOBS.iter().enumerate() {
        let job = slot.load(Relaxed);
        let phase = match job & 3 {
            1 => "translate",
            2 => "create",
            _ => continue,
        };
        let _ = write!(report, " worker={index}/{phase}/{}", job >> 2);
    }
    report
}

#[derive(Default)]
struct Scale {
    sum: u64,
    n: u32,
    previous: i32,
    streak: u8,
    last: Option<Instant>,
}
impl Scale {
    fn push(&mut self, us: u32, target: f64, base: f64) -> Option<f64> {
        if !(1_000..100_000).contains(&us) {
            return None;
        }
        self.n += 1;
        self.sum += u64::from(us);
        if self.n < 300 {
            return None;
        }
        let ratio = self.sum as f64 * target / (self.n as f64 * 1e6);
        self.n = 0;
        self.sum = 0;
        let dir = if ratio > 1.10 {
            -1
        } else if ratio < 0.86 {
            1
        } else {
            0
        };
        if self.previous != dir {
            self.previous = dir;
            self.streak = 0
        }
        self.streak = self.streak.saturating_add(1);
        if dir == 0 || self.streak < 3 || self.last.is_some_and(|t| t.elapsed().as_secs() < 120) {
            return None;
        }
        self.last = Some(Instant::now());
        let next = (base + 0.05 * f64::from(dir)).clamp(0.33, 1.);
        (next != base).then_some(next)
    }
}

static SCALE: AtomicU32 = AtomicU32::new(0);
pub(crate) fn fsr(render: u32, output: u32) {
    if output > 0 && render > 0 {
        SCALE.store(
            ((render as f64 / output as f64) * 10000.0).round() as u32,
            Relaxed,
        );
    }
}
pub(crate) fn frame(us: u32) {
    rotate(us);
    static SET: OnceLock<Option<f64>> = OnceLock::new();
    let Some(&target) = SET
        .get_or_init(|| {
            if std::env::var("JAXE_DRIVE_BENCH").as_deref() == Ok("1") {
                return None;
            }
            let target = std::env::var("JAXE_FSR_TARGET_FPS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(60.);
            (24.0..=360.0).contains(&target).then_some(target)
        })
        .as_ref()
    else {
        return;
    };
    let base = f64::from(SCALE.swap(0, Relaxed)) / 10000.;
    if !(0.33..=1.).contains(&base) {
        return;
    }
    static STATE: std::sync::Mutex<Scale> = std::sync::Mutex::new(Scale {
        sum: 0,
        n: 0,
        previous: 0,
        streak: 0,
        last: None,
    });
    if let Ok(mut s) = STATE.try_lock()
        && let Some(scale) = s.push(us, target, base)
    {
        tracing::info!(
            scale,
            base,
            target,
            "FSR scale recommendation for next launch"
        );
        if let Some(dir) = std::env::var_os("JAXE_LAUNCHER_DIR") {
            let _ = std::fs::write(std::path::Path::new(&dir).join("fsr-recommendation.txt"), {
                let mut line = format!(
                    "Recommended FSR scale {scale:.2} (current {base:.2}, target {target} FPS)"
                );
                if let Ok(profile) = std::env::var("JAXE_FSR_LEARN_PROFILE") {
                    line.push_str(&format!("\n{profile}"));
                }
                line
            });
        }
    }
}
#[test]
fn isolated_hitch_does_not_change_fsr_advice() {
    let mut s = Scale::default();
    assert_eq!(s.push(500000, 60., 0.7), None);
    for _ in 0..899 {
        assert_eq!(s.push(25000, 60., 0.7), None);
    }
    assert!((s.push(25000, 60., 0.7).unwrap() - 0.65).abs() < 0.001);
    assert_eq!(s.push(25000, 60., 0.7), None);
}

#[test]
fn recommendations_require_sustained_fsr_frames_and_do_not_rewrite_settings() {
    // The target and benchmark mode are latched for the lifetime of a process.
    if std::env::var_os("JAXE_TEST_FSR_ADVICE_CHILD").is_none() {
        for mode in [None, Some("0"), Some("1")] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["--exact", "frame_lab::recommendations_require_sustained_fsr_frames_and_do_not_rewrite_settings"])
                .env("JAXE_TEST_FSR_ADVICE_CHILD", "1")
                .env_remove("JAXE_DRIVE_BENCH")
                .env_remove("JAXE_FSR_TARGET_FPS");
            if let Some(mode) = mode {
                child.env("JAXE_DRIVE_BENCH", mode);
            }
            let dir = std::env::temp_dir().join(format!("jaxe-fsr-advice-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let status = child.env("JAXE_LAUNCHER_DIR", &dir).status().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
            assert!(status.success(), "drive benchmark mode {mode:?}");
        }
        return;
    }
    let dir = std::path::PathBuf::from(std::env::var_os("JAXE_LAUNCHER_DIR").unwrap());
    let path = dir.join("fsr-recommendation.txt");
    assert!(!path.exists());
    for _ in 0..900 {
        frame(25_000);
    }
    assert!(!path.exists());
    for _ in 0..900 {
        fsr(700, 1000);
        frame(25_000);
    }
    if std::env::var("JAXE_DRIVE_BENCH").as_deref() == Ok("1") {
        assert!(!path.exists());
        return;
    }
    assert!(std::fs::read_to_string(path).unwrap().contains("0.65"));
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
}

#[test]
#[ignore = "isolated process without pipeline workers"]
fn watchdog_reports_operation_and_worker_transitions() {
    let mut worker = Worker::new(5);
    note(Op::Draw);
    assert!(snapshot().contains("draw thread"));
    worker.set(1);
    assert!(snapshot().contains("waiting 0, translating 1, creating 0"));
    assert!(snapshot().contains("worker=5/translate/1"));
    worker.set(0);
    assert!(!snapshot().contains("worker=5/"));
    worker.set(1);
    assert!(snapshot().contains("worker=5/translate/2"));
    note(Op::Present);
    worker.set(2);
    assert!(snapshot().contains("present thread"));
    assert!(snapshot().contains("waiting 0, translating 0, creating 1"));
    drop(worker);
    assert!(snapshot().contains("waiting 0, translating 0, creating 0"));
}

// Timed phase rotation adapted from ReVIctory ab.rs (97a29c8).
// Only stateless, per-operation choices may change between presents.
const OPTIONS: [&str; 7] = ["overlay", "present", "wc", "empty", "barriers", "worker", "queue"];
struct Rotation {
    seconds: u64,
    bit: [u32; OPTIONS.len()],
    phases: u32,
}

fn parse_rotation(value: &str) -> Option<Rotation> {
    let mut args = value.split(',').map(str::trim);
    let seconds = args.next()?.parse().ok()?;
    if !(2..=3600).contains(&seconds) {
        return None;
    }
    let mut bit = [0; OPTIONS.len()];
    let mut phases = 1;
    for name in args {
        let i = OPTIONS.iter().position(|&s| s == name)?;
        if bit[i] != 0 {
            return None;
        }
        bit[i] = phases;
        phases *= 2;
    }
    (phases > 1).then_some(Rotation {
        seconds,
        bit,
        phases,
    })
}

fn rotation() -> Option<&'static Rotation> {
    static ASKED: OnceLock<Option<Rotation>> = OnceLock::new();
    ASKED
        .get_or_init(|| {
            let value = std::env::var("JAXE_ROTATE").ok()?;
            let plan = parse_rotation(&value);
            if plan.is_none() {
                tracing::warn!("invalid timed policy rotation");
            }
            plan
        })
        .as_ref()
}

static PHASE: AtomicU32 = AtomicU32::new(0);
static HITS: [AtomicU64; OPTIONS.len()] = [const { AtomicU64::new(0) }; OPTIONS.len()];

pub(crate) fn rotating() -> bool {
    rotation().is_some()
}

pub(crate) fn policy(name: &str, fallback: bool) -> bool {
    let Some(plan) = rotation() else {
        return fallback;
    };
    let bit = plan.bit[OPTIONS.iter().position(|s| *s == name).unwrap()];
    if bit == 0 {
        fallback
    } else {
        PHASE.load(Relaxed) & bit != 0
    }
}

pub(crate) fn activated(name: &str) {
    if rotation().is_some() {
        HITS[OPTIONS.iter().position(|s| *s == name).unwrap()].fetch_add(1, Relaxed);
    }
}

fn rotate(us: u32) {
    let Some(plan) = rotation() else { return };
    static CLOCK: std::sync::Mutex<(u64, Vec<u32>)> = std::sync::Mutex::new((0, Vec::new()));
    let mut clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    let current = PHASE.load(Relaxed);
    if clock.0 == 0 {
        tracing::info!(phase = current, bits = ?plan.bit, "timed A/B started [overlay,present,wc,empty,barriers,worker,queue]");
        crate::perflog::mark();
    }
    if clock.0 >= 1_000_000 {
        clock.1.push(us);
    }
    clock.0 += u64::from(us);
    if clock.0 < plan.seconds * 1_000_000 {
        return;
    }
    let hits = HITS.each_ref().map(|n| n.swap(0, Relaxed));
    clock.1.sort_unstable();
    let n = clock.1.len();
    let p99 = clock.1.get(n * 99 / 100).copied();
    let mean = clock
        .1
        .iter()
        .map(|&v| u64::from(v))
        .sum::<u64>()
        .checked_div(n as u64);
    tracing::info!(phase=current, frames=n, mean_us=?mean, p99_us=?p99, activations=?hits,
        "timed A/B finished [overlay,present,wc,empty,barriers,worker,queue]");
    PHASE.store((current + 1) % plan.phases, Relaxed);
    clock.1.clear();
    clock.0 = 0;
}

#[test]
fn rotation_refuses_unsafe_or_duplicate_switches() {
    let p = parse_rotation("10,wc,overlay").unwrap();
    assert_eq!((p.bit, p.phases), ([2, 0, 1, 0, 0, 0, 0], 4));
    let p = parse_rotation("10,empty,barriers").unwrap();
    assert_eq!((p.bit, p.phases), ([0, 0, 0, 1, 2, 0, 0], 4));
    for text in ["1,wc", "4", "3,rt", "5,overlay,overlay"] {
        assert!(parse_rotation(text).is_none());
    }
}

#[test]
fn timed_frames_change_only_selected_policies_and_wrap() {
    if std::env::var_os("JAXE_TEST_ROTATION_CHILD").is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "frame_lab::timed_frames_change_only_selected_policies_and_wrap"])
            .env("JAXE_TEST_ROTATION_CHILD", "1")
            .env("JAXE_ROTATE", "2,present,wc,empty,barriers,worker,queue")
            .env("JAXE_DRIVE_BENCH", "1")
            .output().unwrap();
        assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}", String::from_utf8_lossy(&result.stdout));
        return;
    }
    for (present, wc) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_eq!(policy("present", !present), present);
        assert_eq!(policy("wc", !wc), wc);
        assert!(policy("overlay", true));
        assert!(!policy("overlay", false));
        for _ in 0..99 {
            frame(20_000);
        }
        assert_eq!(policy("present", !present), present);
        frame(20_000);
    }
    for phase in 4..64 {
        assert_eq!(policy("worker", false), phase & 16 != 0);
        assert_eq!(policy("queue", true), phase & 32 != 0);
        assert_eq!(crate::gpu_cost::empty(), phase & 4 != 0);
        assert_eq!(crate::gpu_cost::barriers(), phase & 8 != 0);
        for _ in 0..100 {
            frame(20_000);
        }
    }
    assert_eq!(PHASE.load(Relaxed), 0);
}
