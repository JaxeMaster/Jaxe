//! The title's `Sleep`, passed to the host with the call's place in the
//! title noted for the frame's waits (`jaxe_gpu::framewaits`): its
//! polls sleep where its render thread ends a frame and where one of its
//! pools has run out, and only the place tells those apart.
//!
//! The optional `JAXE_WAIT_SPIN_US` setting (off by default) lets title-imported
//! non-alertable single-object waits poll briefly before blocking in the kernel,
//! reducing wake latency on short worker-job handoffs.
#![allow(non_snake_case)]

use std::hint::spin_loop;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    WaitForSingleObject as host_wait_for_single_object,
    WaitForSingleObjectEx as host_wait_for_single_object_ex,
};

use crate::{HleModule, hle_export, runtime};

/// `Sleep(ms)`: the return address is the place, and it is on the stack
/// only here, before any frame of ours.
#[unsafe(naked)]
extern "system" fn Sleep(_ms: u32) {
    core::arch::naked_asm!("mov rdx, [rsp]", "jmp {from}", from = sym sleep_from)
}

/// `Sleep(ms)` called from `caller`.
extern "system" fn sleep_from(ms: u32, caller: usize) {
    // An offset past the image's end is a caller above the title, and
    // reads as one.
    let place = runtime::main_image()
        .and_then(|base| caller.checked_sub(base))
        .unwrap_or(0);
    let ms = caps()
        .iter()
        .find(|c| c.0 == place)
        .map_or(ms, |c| ms.min(c.1));
    if ms <= 2 {
        pacer();
    }
    let started = jaxe_gpu::queue_trace::title_wait();
    // SAFETY: plain wait.
    jaxe_gpu::framewaits::title_sleep(place, ms, || unsafe {
        windows_sys::Win32::System::Threading::Sleep(ms)
    });
    if let Some(start) = started {
        jaxe_gpu::queue_trace::waited(start, true);
    }
}

/// Test switch `JAXE_SLEEP_CAP=0x25a595c:0,0x1e951bb:1`: the most milliseconds
/// a `Sleep` from each listed place in the title waits, to find which of the
/// title's sleeps hold its frame back.
fn caps() -> &'static [(usize, u32)] {
    static CAPS: std::sync::OnceLock<Vec<(usize, u32)>> = std::sync::OnceLock::new();
    CAPS.get_or_init(|| {
        std::env::var("JAXE_SLEEP_CAP")
            .unwrap_or_default()
            .split(',')
            .filter_map(|e| {
                let (at, ms) = e.trim().split_once(':')?;
                Some((
                    usize::from_str_radix(at.trim().trim_start_matches("0x"), 16).ok()?,
                    ms.trim().parse().ok()?,
                ))
            })
            .collect()
    })
}

/// Maximum spin window accepted from `JAXE_WAIT_SPIN_US`. Longer windows
/// show diminishing returns and can steal CPU time from worker threads.
const MAX_WAIT_SPIN_US: u32 = 200;

/// Poll cadence while a title wait is in its short spin window.
const WAIT_POLL_INTERVAL: Duration = Duration::from_micros(1);

/// Parses `JAXE_WAIT_SPIN_US`, keeping unset or malformed values disabled (0).
fn parse_wait_spin_us(raw: Option<&str>) -> u32 {
    raw.and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0)
        .min(MAX_WAIT_SPIN_US)
}

/// Reads the opt-in spin window once before title imports are resolved.
fn wait_spin_us() -> u32 {
    static SPIN_US: OnceLock<u32> = OnceLock::new();
    *SPIN_US.get_or_init(|| {
        let raw = std::env::var("JAXE_WAIT_SPIN_US").ok();
        let requested = raw
            .as_deref()
            .and_then(|value| value.trim().parse::<u32>().ok());
        let spin_us = parse_wait_spin_us(raw.as_deref());
        if let Some(requested) = requested {
            if requested > MAX_WAIT_SPIN_US {
                tracing::warn!(
                    requested_us = requested,
                    max_us = MAX_WAIT_SPIN_US,
                    "JAXE_WAIT_SPIN_US was clamped"
                );
            }
        } else if raw.is_some() {
            tracing::warn!("invalid JAXE_WAIT_SPIN_US; wait polling remains disabled");
        }
        if spin_us != 0 {
            tracing::info!(
                spin_us,
                "opt-in title wait polling enabled (non-alertable single-object waits)"
            );
        }
        spin_us
    })
}

/// Polls a waitable object briefly before falling back to the blocking wait.
/// A zero-timeout poll acquires/auto-resets the object when signaled, so any
/// non-`WAIT_TIMEOUT` result belongs to the caller and is returned at once.
#[inline]
fn wait_with_spin(timeout_ms: u32, spin_us: u32, mut wait: impl FnMut(u32) -> u32) -> u32 {
    if timeout_ms == 0 || spin_us == 0 {
        return wait(timeout_ms);
    }
    let deadline = Instant::now() + Duration::from_micros(u64::from(spin_us));
    let mut first_poll = true;
    loop {
        if !first_poll && Instant::now() >= deadline {
            break;
        }
        first_poll = false;
        let result = wait(0);
        if result != WAIT_TIMEOUT {
            return result;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let next_poll = now + WAIT_POLL_INTERVAL;
        while {
            let now = Instant::now();
            now < next_poll && now < deadline
        } {
            spin_loop();
        }
    }
    wait(timeout_ms)
}

/// Alertable waits bypass spin polling so APC delivery stays with the host API.
#[inline]
fn wait_ex_with_spin(
    timeout_ms: u32,
    spin_us: u32,
    alertable: i32,
    mut wait: impl FnMut(u32, i32) -> u32,
) -> u32 {
    if alertable != 0 {
        return wait(timeout_ms, alertable);
    }
    wait_with_spin(timeout_ms, spin_us, |timeout| wait(timeout, alertable))
}

#[cfg(any(feature = "diagnostics", feature = "bench"))]
mod handoff {
    use super::*;
    #[cfg(feature = "diagnostics")]
    use jaxe_gpu::mip_trace::{self, Kind};
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError, WAIT_OBJECT_0};

    // Colliding slots can only add extra records. Full opaque labels are
    // computed by the recorder, and no wait result depends on this table.
    fn active(handle: HANDLE) -> &'static AtomicU32 {
        static SLOTS: [AtomicU32; 4096] = [const { AtomicU32::new(0) }; 4096];
        &SLOTS[(handle as usize >> 2) % SLOTS.len()]
    }

    pub(super) fn wait(handle: HANDLE, call: impl FnOnce() -> u32) -> u32 {
        #[cfg(feature = "diagnostics")]
        let time = mip_trace::span(Kind::Wait, handle as u64);
        #[cfg(feature = "diagnostics")]
        let observing = time.is_some();
        #[cfg(not(feature = "diagnostics"))]
        let observing = false;
        #[cfg(feature = "bench")]
        let probe = jaxe_gpu::producer_trace::handoff_start(true);
        #[cfg(not(feature = "bench"))]
        let probe: Option<Instant> = None;
        if !observing && probe.is_none() {
            return call();
        }
        let slot = active(handle);
        slot.fetch_add(1, Ordering::AcqRel);
        let result = call();
        // SAFETY: save the host result before touching the tracer.
        let error = unsafe { GetLastError() };
        slot.fetch_sub(1, Ordering::AcqRel);
        #[cfg(feature = "bench")]
        if result == WAIT_OBJECT_0
            && let Some(start) = probe
        {
            jaxe_gpu::producer_trace::handoff_end(start, handle as usize, true);
        }
        #[cfg(feature = "diagnostics")]
        if let Some(mut time) = time {
            if result != WAIT_OBJECT_0 {
                time.other_wait();
            }
            drop(time);
        }
        // SAFETY: restore the calling thread's last error.
        unsafe { SetLastError(error) };
        result
    }

    pub(super) extern "system" fn ReleaseSemaphore(
        handle: HANDLE,
        count: i32,
        prior: *mut i32,
    ) -> i32 {
        let observed = active(handle).load(Ordering::Acquire) != 0;
        #[cfg(feature = "diagnostics")]
        let time = if observed {
            mip_trace::span(Kind::Release, handle as u64)
        } else {
            None
        };
        #[cfg(feature = "bench")]
        let probe = observed
            .then(|| jaxe_gpu::producer_trace::handoff_start(false))
            .flatten();
        // SAFETY: forward the handle, release count and optional output unchanged.
        let result = unsafe {
            windows_sys::Win32::System::Threading::ReleaseSemaphore(handle, count, prior)
        };
        #[cfg(feature = "bench")]
        if result != 0
            && let Some(start) = probe
        {
            // SAFETY: preserve the calling thread's last error across the trace.
            let error = unsafe { GetLastError() };
            jaxe_gpu::producer_trace::handoff_end(start, handle as usize, false);
            unsafe { SetLastError(error) };
        }
        #[cfg(feature = "diagnostics")]
        if let Some(mut time) = time {
            // SAFETY: both operations refer to this thread's last error.
            let error = unsafe { GetLastError() };
            if result == 0 {
                time.failed_release();
            }
            drop(time);
            unsafe { SetLastError(error) };
        }
        result
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn mip_trace_keeps_semaphore_semantics_and_defers_output() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::CreateSemaphoreW;

        if std::env::var_os("JAXE_TEST_MIP_TRACE").is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    std::thread::current().name().unwrap(),
                    "--nocapture",
                ])
                .env("JAXE_TEST_MIP_TRACE", "1")
                .env("JAXE_DRIVE_BENCH", "1")
                .env("JAXE_MIP_TRACE", "1")
                .env("JAXE_WAIT_SPIN_US", "0")
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&child.stdout);
            assert!(
                child.status.success() && output.contains("1 passed"),
                "{output} {}",
                String::from_utf8_lossy(&child.stderr)
            );
            return;
        }
        let exports = module().exports;
        for name in [
            "WaitForSingleObject",
            "WaitForSingleObjectEx",
            "ReleaseSemaphore",
        ] {
            assert!(exports.iter().any(|e| e.name == name));
        }
        let dir = std::env::temp_dir().join(format!("jaxe-mip-trace-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("mip-trace.csv");
        mip_trace::arm().unwrap();
        mip_trace::start(Instant::now());
        // SAFETY: unnamed private semaphore, owned until the waiter joins.
        let handle = unsafe { CreateSemaphoreW(std::ptr::null(), 0, 1, std::ptr::null()) };
        assert!(!handle.is_null());
        let raw = handle as usize;
        let waiter = std::thread::spawn(move || WaitForSingleObject(raw as HANDLE, 5000));
        let deadline = Instant::now() + Duration::from_secs(3);
        while active(handle).load(Ordering::Acquire) == 0 {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(ReleaseSemaphore(handle, 0, std::ptr::null_mut()), 0);
        let mut previous = -1;
        assert_ne!(ReleaseSemaphore(handle, 1, &mut previous), 0);
        assert_eq!(previous, 0);
        assert_eq!(waiter.join().unwrap(), WAIT_OBJECT_0);
        assert_eq!(WaitForSingleObjectEx(handle, 1, 0), WAIT_TIMEOUT);
        // SAFETY: no pending wait remains.
        unsafe { CloseHandle(handle) };
        assert!(!file.exists());
        mip_trace::finish(&dir).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let field = |name: &str| {
            let rows: Vec<_> = text
                .lines()
                .filter(|l| l.split(',').nth(3) == Some(name))
                .collect();
            assert_eq!(rows.len(), 1, "{text}");
            rows[0].split(',').collect::<Vec<_>>()
        };
        let wait = field("Wait");
        let signal = field("Release");
        assert_eq!(wait[4], signal[4]);
        assert_eq!(field("FailedRelease")[4], wait[4]);
        assert_ne!(wait[2], signal[2]);
        assert_ne!(wait[4], raw.to_string());
        let start = signal[0].parse::<u64>().unwrap();
        assert!(wait[0].parse::<u64>().unwrap() <= start && start <= wait[1].parse().unwrap());
        assert!(text.ends_with("dropped=0\n"));
        assert!(mip_trace::finish(&dir).is_err());
        assert_eq!(text, std::fs::read_to_string(&file).unwrap());
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}

/// Title `WaitForSingleObject` with opt-in spin polling before blocking.
extern "system" fn WaitForSingleObject(handle: HANDLE, timeout_ms: u32) -> u32 {
    let start = jaxe_gpu::queue_trace::title_wait();
    let result = wait_with_spin(timeout_ms, wait_spin_us(), |timeout| {
        // SAFETY: forwards the title's handle and timeout to the host API.
        let call = || unsafe { host_wait_for_single_object(handle, timeout) };
        #[cfg(any(feature = "diagnostics", feature = "bench"))]
        if timeout != 0 {
            return handoff::wait(handle, call);
        }
        call()
    });
    record_title_wait(start, result)
}

fn record_title_wait(start: Option<Instant>, result: u32) -> u32 {
    // On failure the calling thread must still see the host's last error.
    if result != windows_sys::Win32::Foundation::WAIT_FAILED
        && let Some(start) = start
    {
        jaxe_gpu::queue_trace::waited(start, false);
    }
    result
}

/// Title `WaitForSingleObjectEx`; alertable waits are never spin-polled.
extern "system" fn WaitForSingleObjectEx(handle: HANDLE, timeout_ms: u32, alertable: i32) -> u32 {
    let start = jaxe_gpu::queue_trace::title_wait();
    let result = wait_ex_with_spin(
        timeout_ms,
        wait_spin_us(),
        alertable,
        |timeout, alertable| {
            // SAFETY: forwards the title's handle, timeout, and alertable flag.
            let call = || unsafe { host_wait_for_single_object_ex(handle, timeout, alertable) };
            #[cfg(any(feature = "diagnostics", feature = "bench"))]
            if timeout != 0 {
                return handoff::wait(handle, call);
            }
            call()
        },
    );
    record_title_wait(start, result)
}

thread_local! {
    /// This thread's sleeps of 2 ms or less so far, and its processor time
    /// and the clock at the 100th.
    static SHORT: std::cell::Cell<(u32, u64, Option<Instant>)> =
        const { std::cell::Cell::new((0, 0, None)) };
}

/// The slots of [`sound_pacers`] in use: pacers in the sound class now.
static PACERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Slots given back so far, by pacers that ended ([`PacerSlot`]).
static FREED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A slot of [`PACERS`] the calling thread holds, with its task in the
/// sound class: when the thread ends, the thread leaves the class and the
/// slot is free for the next pacer. (The title's loading screens have pacers
/// of their own, which end; they kept their slots, and the pacers of play
/// found none.)
struct PacerSlot(usize);

impl Drop for PacerSlot {
    fn drop(&mut self) {
        super::audio::leave_sound_class(self.0);
        PACERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        FREED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

thread_local! {
    /// The slot this thread holds, if any.
    static SLOT: std::cell::RefCell<Option<PacerSlot>> = const { std::cell::RefCell::new(None) };
    /// Times this thread was taken for a pacer and found no free slot.
    static REFUSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Takes a free slot of [`sound_pacers`] for the calling thread and puts it
/// in the sound class; false if none is free or Windows refused.
fn take_slot() -> bool {
    use std::sync::atomic::Ordering;
    let max = sound_pacers();
    if PACERS
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < max).then_some(n + 1))
        .is_err()
    {
        return false;
    }
    match super::audio::sound_class_task() {
        Some(task) => {
            SLOT.with_borrow_mut(|slot| *slot = Some(PacerSlot(task)));
            true
        }
        None => {
            PACERS.fetch_sub(1, Ordering::AcqRel);
            false
        }
    }
}

/// The title paces its sound with threads that sleep 1 and 2 ms, over and
/// over, and signal the mixer between: clocks, not workers. Left at normal
/// priority beside a dozen of its own at the highest, on a PC whose cores are
/// all busy their signal came 9 to 25 ms late about once a picture frame,
/// and the sound broke up with it. A thread that has
/// slept 2 ms or less 600 times and worked under 30 % of the time between its
/// 100th and 600th such sleep is taken for one of them: up to
/// [`sound_pacers`] (three by default) are put in Windows' class for sound
/// threads (`JAXE_SOUND_THREADS=0`: none). A pacer that ends gives its slot
/// back ([`PacerSlot`]); one that found every slot taken is judged again
/// after another 600 short sleeps (a second or two), until it gets one.
fn pacer() {
    let (n, cpu, at) = SHORT.get();
    if n > 600 {
        return;
    }
    let n = n + 1;
    if n == 100 {
        SHORT.set((n, thread_cpu(), Some(Instant::now())));
        return;
    }
    SHORT.set((n, cpu, at));
    if n != 600 || !super::audio::sound_threads() {
        return;
    }
    let Some(at) = at else { return };
    let wall = (at.elapsed().as_nanos() / 100) as u64;
    let busy = thread_cpu().saturating_sub(cpu) * 100 / wall.max(1);
    let pacing = busy < 30;
    let class = pacing && take_slot();
    let refused = REFUSED.get();
    if pacing && !class {
        // Judged again once it has slept short another 600 times.
        SHORT.set((0, 0, None));
        REFUSED.set(refused + 1);
        if refused > 0 {
            // Said once, the first time.
            return;
        }
    }
    #[cfg(windows)]
    // SAFETY: the current thread's id.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    let thread = 0u32;
    tracing::info!(
        thread,
        busy_percent = busy,
        class,
        retried = refused,
        in_use = PACERS.load(std::sync::atomic::Ordering::Relaxed),
        slots = sound_pacers(),
        freed = FREED.load(std::sync::atomic::Ordering::Relaxed),
        "a thread of the title sleeps 1 and 2 ms over and over (sound class if `class`; \
         a pacer refused for want of a slot is judged again until one is free)"
    );
}

/// The most pacing threads [`pacer`] puts in the sound class:
/// `JAXE_SOUND_PACERS=<1..32>`, three when unset or not a number.
///
/// Why: before slots were given back ([`PacerSlot`]), the first three threads taken
/// for pacers can be seen while the title loads, before its sound starts
/// (an RX 6900 XT / i5-12600K run: three taken by 16:26:31, the title's
/// first sound packet decoded at 16:26:38, and the fourteen pacers found
/// after it all left at normal priority while the sound crackled).
fn sound_pacers() -> u32 {
    static MAX: OnceLock<u32> = OnceLock::new();
    *MAX.get_or_init(|| parse_sound_pacers(std::env::var("JAXE_SOUND_PACERS").ok().as_deref()))
}

/// [`sound_pacers`] of the switch's value.
fn parse_sound_pacers(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&n| n >= 1)
        .map_or(3, |n| n.min(32))
}

/// The calling thread's processor time, in 100 ns.
fn thread_cpu() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the current thread's pseudo-handle and outputs of the right kind.
    unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut made,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ticks(kernel) + ticks(user)
}

pub(crate) fn module() -> HleModule {
    let mut exports = vec![hle_export!(Sleep)];
    // Export wait hooks only when explicitly enabled so the default path
    // adds zero per-wait overhead.
    #[cfg(feature = "diagnostics")]
    let trace = crate::benchfly::on() && jaxe_gpu::mip_trace::requested();
    #[cfg(not(feature = "diagnostics"))]
    let trace = false;
    #[cfg(feature = "bench")]
    let trace = trace || jaxe_gpu::producer_trace::requested();
    if wait_spin_us() != 0 || trace {
        exports.push(hle_export!(WaitForSingleObject));
        exports.push(hle_export!(WaitForSingleObjectEx));
    }
    #[cfg(any(feature = "diagnostics", feature = "bench"))]
    if trace {
        use handoff::ReleaseSemaphore;
        exports.push(hle_export!(ReleaseSemaphore));
    }
    HleModule {
        name: "waits",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-synch-*"],
        exports,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

    /// A pacer's slot comes back when its thread ends, so the next pacer
    /// finds one.
    #[test]
    fn pacer_slots_come_back_when_threads_end() {
        use std::sync::atomic::Ordering;
        let freed = FREED.load(Ordering::Relaxed);
        for _ in 0..(sound_pacers() + 2) {
            let took = std::thread::spawn(|| {
                let took = take_slot();
                assert_eq!(PACERS.load(Ordering::Relaxed) >= 1, took);
                took
            })
            .join()
            .unwrap();
            // Windows may refuse the class (a service without it): then
            // there is no slot to give back.
            if !took {
                return;
            }
            assert_eq!(PACERS.load(Ordering::Relaxed), 0);
        }
        assert_eq!(FREED.load(Ordering::Relaxed) - freed, sound_pacers() + 2);
    }

    #[test]
    fn spin_setting_is_off_by_default_and_bounded() {
        assert_eq!(parse_wait_spin_us(None), 0);
        assert_eq!(parse_wait_spin_us(Some("0")), 0);
        assert_eq!(parse_wait_spin_us(Some(" 50 ")), 50);
        assert_eq!(parse_wait_spin_us(Some("200")), 200);
        assert_eq!(parse_wait_spin_us(Some("201")), MAX_WAIT_SPIN_US);
        assert_eq!(parse_wait_spin_us(Some("bad")), 0);
    }

    #[test]
    fn sound_pacers_default_and_bounds() {
        assert_eq!(parse_sound_pacers(None), 3);
        assert_eq!(parse_sound_pacers(Some("")), 3);
        assert_eq!(parse_sound_pacers(Some("bad")), 3);
        assert_eq!(parse_sound_pacers(Some("0")), 3);
        assert_eq!(parse_sound_pacers(Some(" 8 ")), 8);
        assert_eq!(parse_sound_pacers(Some("32")), 32);
        assert_eq!(parse_sound_pacers(Some("100")), 32);
    }

    #[test]
    fn signaled_poll_returns_immediately() {
        let mut calls = Vec::new();
        let result = wait_with_spin(100, 50, |timeout| {
            calls.push(timeout);
            WAIT_OBJECT_0
        });
        assert_eq!(result, WAIT_OBJECT_0);
        assert_eq!(calls, [0]);
    }

    #[test]
    fn alertable_waits_bypass_spin() {
        let mut calls = Vec::new();
        let result = wait_ex_with_spin(17, 50, 1, |timeout, alertable| {
            calls.push((timeout, alertable));
            WAIT_TIMEOUT
        });
        assert_eq!(result, WAIT_TIMEOUT);
        assert_eq!(calls, [(17, 1)]);
    }

    #[test]
    fn auto_reset_event_consumed_once() {
        // SAFETY: local auto-reset event created and closed within this test.
        unsafe {
            let ev = CreateEventW(std::ptr::null(), 0, 1, std::ptr::null());
            assert!(!ev.is_null());
            let r1 = wait_with_spin(100, 50, |t| host_wait_for_single_object(ev, t));
            assert_eq!(r1, WAIT_OBJECT_0);
            let r2 = host_wait_for_single_object(ev, 0);
            assert_eq!(r2, WAIT_TIMEOUT);
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
}
