//! Native swap chains only. The presenter lock serializes access across resize and present.
use super::*;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

mod panel;
pub(super) use panel::display_changed;

struct Job {
    frame: u64,
    chain: IDXGISwapChain3,
    flags: DXGI_PRESENT,
    done: SyncSender<(windows::core::HRESULT, Instant, Instant)>,
}

struct Pending {
    result: Receiver<(windows::core::HRESULT, Instant, Instant)>,
    flown: u64,
    air: u64,
    called: Instant,
}

pub(super) struct Schedule {
    fence: Option<(ID3D12Fence, Latency)>,
    depth: u64,
    submitted: u64,
    sender: Option<SyncSender<Job>>,
    pending: Option<Pending>,
    auto_vrr: bool,
    vrr: Option<std::time::Duration>,
    last: Option<Instant>,
}

fn target(number: u64, depth: u64) -> u64 {
    number.saturating_sub(depth - 1)
}

// Tearing is a prerequisite. Automatic pacing also requires an advertised range.
#[derive(Debug, PartialEq)]
enum Pacing {
    Off,
    Auto,
    Manual(std::time::Duration),
}

fn interval(hz: f64) -> std::time::Duration {
    std::time::Duration::from_secs_f64(1.0 / (hz - 3.0))
}

fn pacing(
    native: bool,
    tearing: bool,
    synced: bool,
    measuring: bool,
    ceiling: Option<&str>,
) -> Pacing {
    if !native || !tearing || synced || measuring {
        return Pacing::Off;
    }
    let value = ceiling.unwrap_or("auto").trim();
    if value.eq_ignore_ascii_case("auto") {
        return Pacing::Auto;
    }
    match value.parse::<f64>() {
        Ok(hz) if (48.0..=1000.).contains(&hz) => Pacing::Manual(interval(hz)),
        _ => Pacing::Off,
    }
}

#[test]
fn vrr_defaults_to_auto_on_native_unsynced_play_only() {
    for hz in [None, Some("auto")] {
        assert_eq!(pacing(true, true, false, false, hz), Pacing::Auto);
        assert_eq!(pacing(true, true, false, true, hz), Pacing::Off);
    }
    for hz in ["0", "off", "NaN", "47", "1001"] {
        assert_eq!(pacing(true, true, false, false, Some(hz)), Pacing::Off);
    }
    for (native, tear, sync) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        for hz in [None, Some("144")] {
            assert_eq!(pacing(native, tear, sync, false, hz), Pacing::Off);
        }
    }
    assert_eq!(
        pacing(true, true, false, false, Some("144")),
        Pacing::Manual(std::time::Duration::from_secs_f64(1.0 / 141.0))
    );
    assert_eq!(pacing(true, true, false, true, Some("144")), Pacing::Off);
}

impl Schedule {
    pub(super) fn pace(&mut self, generated: bool) {
        if generated {
            self.last = None;
            return;
        }
        if self.auto_vrr && panel::changed() {
            self.vrr = panel::ceiling().map(interval);
            self.last = None;
            tracing::info!(vrr = ?self.vrr, "display changed, updating automatic pacing");
        }
        let Some(interval) = self.vrr else {
            return;
        };
        if let Some(last) = self.last {
            let remaining = interval.saturating_sub(last.elapsed());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }
        }
        // Never repay a slow frame with a burst of too-early presents.
        self.last = Some(Instant::now());
    }

    pub(super) fn new(host: &Host, native: bool) -> Self {
        let depth = frames_in_flight(std::env::var("JAXE_FRAMES_IN_FLIGHT").ok().as_deref()) as u64;
        let fence = (native && jaxe_core::config::frame_feature("JAXE_FRAME_FENCES"))
            .then(|| {
                // SAFETY: private auto-reset event, kept for the lifetime of the fence.
                unsafe {
                    Some((
                        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?,
                        Latency(CreateEventW(None, false, false, None).ok()?),
                    ))
                }
            })
            .flatten();
        let sender = (native && jaxe_core::config::frame_feature("JAXE_DEFER_PRESENT"))
            .then(|| {
                let (tx, rx) = sync_channel::<Job>(1);
                std::thread::Builder::new()
                    .name("native-present".into())
                    .spawn(move || {
                        while let Ok(job) = rx.recv() {
                            let at = Instant::now();
                            #[cfg(feature = "diagnostics")]
                            let timing = crate::mip_trace::span(crate::mip_trace::Kind::Present, 0);
                            // SAFETY: caller waits for this result before it next touches the chain.
                            let hr = unsafe { job.chain.Present(0, job.flags) };
                            let finished = Instant::now();
                            #[cfg(feature = "diagnostics")]
                            drop(timing);
                            present_csv::record(job.frame, true, true, finished.saturating_duration_since(at), hr.0);
                            let _ = job.done.send((hr, at, finished));
                        }
                    })
                    .ok()?;
                Some(tx)
            })
            .flatten();
        let pacing = pacing(
            native,
            TEARING.load(Ordering::Relaxed),
            vsync(),
            std::env::var("JAXE_DRIVE_BENCH").is_ok_and(|s| s.trim() == "1")
                || crate::frame_lab::rotating()
                || (cfg!(feature = "bench") && std::env::var_os("JAXE_BENCH_DISPLAY_HZ").is_some()),
            std::env::var("JAXE_VRR_HZ").ok().as_deref(),
        );
        let vrr = match pacing {
            Pacing::Off => None,
            Pacing::Manual(target) => Some(target),
            Pacing::Auto => panel::ceiling().map(interval),
        };
        tracing::info!(
            ?pacing,
            ?vrr,
            depth,
            fences = fence.is_some(),
            deferred = sender.is_some(),
            "native frame scheduling"
        );
        Self {
            depth,
            fence,
            submitted: 0,
            sender,
            pending: None,
            auto_vrr: pacing == Pacing::Auto,
            vrr,
            last: None,
        }
    }

    pub(super) fn native(&self) -> bool {
        self.fence.is_some() || self.sender.is_some()
    }

    pub(super) fn begin(&mut self) {
        if let Some(pending) = self.pending.take() {
            let Ok((hr, at, finished)) = pending.result.recv() else {
                fail(format_args!("presentation worker stopped"))
            };
            completed_present(hr, true, at, finished);
            present_ahead(
                pending.flown,
                pending.air,
                finished.saturating_duration_since(pending.called),
            );
            if hr.0 != 0 {
                self.sender = None;
            }
        }
        let Some((fence, event)) = &self.fence else {
            return;
        };
        let value = target(self.submitted, self.depth);
        // SAFETY: only one outstanding wait, and only for an already signalled value.
        unsafe {
            if fence.GetCompletedValue() < value
                && (fence.SetEventOnCompletion(value, event.0).is_err()
                    || WaitForSingleObject(event.0, 100)
                        != windows::Win32::Foundation::WAIT_OBJECT_0)
            {
                tracing::warn!("frame fence wait unavailable, resuming ordinary scheduling");
                self.fence = None;
            }
        }
    }

    pub(super) fn signal(&mut self, host: &Host) {
        if let Some((fence, _)) = &self.fence {
            self.submitted += 1;
            // SAFETY: the corresponding present copy has been submitted to this queue.
            if let Err(e) =
                unsafe { host.queues[crate::queues::GRAPHICS].Signal(fence, self.submitted) }
            {
                tracing::warn!(%e,"disabling frame fence");
                self.fence = None;
            } else {
                arm(fence, target(self.submitted, self.depth));
                if self.submitted == 1 {
                    tracing::info!("first native frame fence submitted");
                }
            }
        }
    }

    pub(super) fn defer(&mut self, chain: &IDXGISwapChain3, flown: u64, air: u64) -> bool {
        let Some(sender) = &self.sender else {
            return false;
        };
        if flown == 0 || present_interval() != 0 {
            return false;
        }
        let (done, result) = sync_channel(1);
        let called = Instant::now();
        if sender
            .send(Job {
                frame: crate::frame::current(),
                chain: chain.clone(),
                flags: present_flags(),
                done,
            })
            .is_err()
        {
            self.sender = None;
            return false;
        }
        self.pending = Some(Pending {
            result,
            flown,
            air,
            called,
        });
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::info!("first native present deferred"));
        true
    }
}
impl Drop for Schedule {
    fn drop(&mut self) {
        self.begin();
    }
}

#[test]
fn pacing_waits_only_for_oldest_in_flight_frame() {
    assert_eq!(target(0, 3), 0);
    assert_eq!(target(1, 2), 0);
    assert_eq!(target(2, 2), 1);
    assert_eq!(target(8, 3), 6);
    assert_eq!(target(8, 1), 8);
}

// Publish only an already signalled native graphics fence. Admission uses
// its own event, never the presenter's mutex (present can submit work).
struct Admission {
    fence: ID3D12Fence,
    target: u64,
}
static GATE: std::sync::Mutex<Option<Admission>> = std::sync::Mutex::new(None);
static ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn arm(fence: &ID3D12Fence, value: u64) {
    if value == 0 || !crate::stream_work::frame_gate() {
        return;
    }
    let mut slot = GATE.lock().unwrap_or_else(|e| e.into_inner());
    *slot = Some(Admission {
        fence: fence.clone(),
        target: value,
    });
    ARMED.store(true, Ordering::Release);
}

thread_local! {
    // Successful waits consume the auto-reset event. Never reuse an event
    // with an outstanding notification after a timeout or failed wait.
    static READY: std::cell::RefCell<Option<Latency>> = const { std::cell::RefCell::new(None) };
}

fn wait_for_admission(gate: &Admission, timeout_ms: u32) -> bool {
    // SAFETY: the armed fence stays alive through registration and the wait.
    unsafe {
        if gate.fence.GetCompletedValue() >= gate.target {
            return true;
        }
        READY.with_borrow_mut(|ready| {
            let Some(event) = ready
                .take()
                .or_else(|| CreateEventW(None, false, false, None).ok().map(Latency))
            else {
                return false;
            };
            if gate
                .fence
                .SetEventOnCompletion(gate.target, event.0)
                .is_err()
                || WaitForSingleObject(event.0, timeout_ms)
                    != windows::Win32::Foundation::WAIT_OBJECT_0
            {
                return false;
            }
            *ready = Some(event);
            true
        })
    }
}

pub(super) fn first_submission() {
    if !ARMED.load(Ordering::Acquire) {
        return;
    }
    // Serialize the first admission with competing submissions and rearming.
    let mut slot = GATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(gate) = slot.take()
        && !wait_for_admission(&gate, 100)
    {
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| {
            tracing::warn!("frame admission wait unavailable, using presenter fallback")
        });
    }
    ARMED.store(false, Ordering::Release);
}

#[test]
#[ignore = "isolated D3D12 host, JAXE_FRAME_GATE=1"]
fn admission_waits_for_a_native_fence_only_once() {
    assert!(crate::stream_work::frame_gate());
    let h = host().unwrap();
    // SAFETY: private, CPU-signalled fence for an isolated gate.
    let fence: ID3D12Fence = unsafe { h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    // Seed a known auto-reset handle to check reuse even if the signaling
    // thread wins the race and the first call needs no wait.
    // SAFETY: the thread-local wrapper owns the new event.
    let handle = unsafe { CreateEventW(None, false, false, None) }.unwrap();
    READY.with_borrow_mut(|event| *event = Some(Latency(handle)));
    arm(&fence, 1);
    let signal = fence.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(5));
        // SAFETY: signal the sole value this gate can wait on.
        unsafe { signal.Signal(1) }.unwrap();
    });
    first_submission();
    // SAFETY: the test holds the live fence through thread completion.
    assert_eq!(unsafe { fence.GetCompletedValue() }, 1);
    assert!(!ARMED.load(Ordering::Acquire));
    first_submission();
    t.join().unwrap();
    let gate = Admission { fence, target: 2 };
    READY.with_borrow(|event| assert_eq!(event.as_ref().unwrap().0, handle));
    assert!(!wait_for_admission(&gate, 0));
    READY.with_borrow(|event| assert!(event.is_none()));
    // SAFETY: this test is the sole signaler and owns the fence.
    unsafe { gate.fence.Signal(2).unwrap() };
    assert!(wait_for_admission(&gate, 0));
    READY.with_borrow(|event| assert!(event.is_none()));
}
