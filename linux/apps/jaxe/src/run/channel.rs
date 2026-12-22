use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use jaxe_core::bench_stats::{self, SegmentBoundary, ShaderObjectCache};
use jaxe_core::hud::Level;
use jaxe_gpu::frame::{
    PresentSample, PresentSamples, begin_present_drain, drain_present_samples, latest_present_id,
    start_present_sampling, stop_present_sampling, try_stop_present_sampling,
};
use jaxe_runtime::script_hook::{
    BenchmarkFlightEvent, BenchmarkFlightHooks, BenchmarkRunOutcome, BenchmarkSegment, BenchmarkSessionEvent,
    BenchmarkSessionHooks, install_benchmark_flight_hooks, install_benchmark_present_id_reader,
    install_benchmark_session_hooks,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::benchmark::{
    Event, EventKind, FocusLoss, HudSamplerSpan, MonotonicNs, RouteHash, RunOutcome, Segment,
    measured_hud_levels,
};

pub use jaxe_core::measurement::Progress;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case")]
pub enum Message {
    Coverage {
        first: bool,
        all: bool,
        poisoned: Option<String>,
    },
    Probed {
        hash: Option<String>,
        micros: u64,
        peak_ram: u64,
        cached: bool,
    },
    Performance {
        batch: Box<jaxe_gpu::light::Batch>,
    },
    Dispatches {
        rows: Vec<[u64; 6]>,
        paths: Vec<jaxe_core::measurement::ComputePath>,
    },
    BenchmarkRun {
        run_id: String,
        payload: Box<Message>,
    },
    BenchmarkStarted {
        epoch: u64,
        hash: Option<RouteHash>,
    },
    BenchmarkCacheOpened { cache: ShaderObjectCache },
    BenchmarkStartupTimedOut,
    BenchmarkMenu { graphics: crate::benchmark::provenance::MenuGraphics },
    Started,
    Progress(Progress),
    Checkpoint,
    Finished,
    Failed { why: String },
    DeviceLost { why: String },
    OutOfMemory { available_mib: u64, ram_mib: u64 },
    NoDisplay,
    View(jaxe_core::measurement::view::View),
    RouteMarker { at_us: u64 },
    RouteProgress { permille: u32 },
    Dwell { entering: bool, at_us: u64 },
    RouteDone,
    RouteLost { why: String },
    BenchmarkRoute {
        hash: RouteHash,
    },
    BenchmarkTitle {
        build_id: String,
    },
    BenchmarkGpu {
        vendor: u32,
        device: u32,
        name: String,
    },
    BenchmarkDisplay {
        output: [u32; 2],
        render: [u32; 2],
        upscaler: String,
        frame_generation: bool,
    },
    BenchmarkFrameGeneration {
        active: bool,
    },
    BenchmarkEvent {
        event: Event,
    },
    BenchmarkFlush {
        seq: u64,
        at_ns: MonotonicNs,
        lost_events: u64,
        no_present_progress: bool,
    },
}

pub struct Channel(Mutex<File>);

impl Channel {
    pub fn adopt(fd: RawFd) -> Self {
        Self(Mutex::new(File::from(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    pub fn send(&self, message: &Message) {
        let _ = self.write(message);
    }

    pub fn write(&self, message: &Message) -> io::Result<()> {
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        self.0.lock().unwrap_or_else(|p| p.into_inner()).write_all(line.as_bytes())
    }
}

pub fn listen(from: impl Read, mut heard: impl FnMut(Message, u64)) -> u64 {
    let mut lost = 0;
    for line in BufReader::new(from).lines() {
        let Ok(line) = line else {
            return lost + 1;
        };
        match serde_json::from_str(&line) {
            Ok(message) => heard(message, lost),
            Err(_) => lost += 1,
        }
    }
    lost
}

pub fn handoff<T: DeserializeOwned>(fd: RawFd) -> Result<T, String> {
    let mut text = String::new();
    let mut file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    file.rewind()
        .and_then(|()| file.read_to_string(&mut text))
        .map_err(|error| format!("reading what the run handed over: {error}"))?;
    serde_json::from_str(&text).map_err(|error| format!("what the run handed over: {error}"))
}

const ACK_TIMEOUT: Duration = Duration::from_secs(30);

static SINK: OnceLock<BenchmarkSink> = OnceLock::new();
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

struct BenchmarkSink {
    channel: &'static Channel,
    ack: Mutex<BufReader<UnixStream>>,
    origin_ns: u64,
    /// Run messages the pump could not write; the run's flush counts them, after the pump's last write.
    sent_lost: AtomicU64,
    wake: Condvar,
    /// Taken under `state` and held while writing without it, so a flush never overtakes samples.
    writing: Mutex<()>,
    state: Mutex<SinkState>,
}

#[derive(Default)]
struct SinkState {
    next_route: Option<RouteHash>,
    fidelityfx: Option<([u32; 2], [u32; 2], String)>,
    run: Option<Producer>,
}

struct Producer {
    id: String,
    lost: u64,
    presents: Vec<PresentSample>,
    shown_presents: Vec<jaxe_gpu::frame::ShownPresent>,
    hud_samples: Vec<jaxe_gpu::frame::HudSample>,
    hud_sampler_incomplete: bool,
    boundaries: Vec<SegmentBoundary>,
    focus_losses: Vec<FocusLoss>,
    measured: bool,
    upscaling: Option<(jaxe_gpu::upscaler::Dispatch, u64)>,
    next_memory: Instant,
    sampling: bool,
    /// Whether frame generation served the title when sampling stopped: it may resume after.
    generated: Option<bool>,
    no_present_progress: bool,
    /// The run's messages in order, not sent yet: only the pump and the run's flush send them.
    unsent: Vec<Message>,
}

pub(crate) fn install_benchmark(
    benchmark: &super::session::TitleBenchmark,
    channel: &'static Channel,
) -> anyhow::Result<()> {
    let super::session::TitleBenchmark { origin_ns, ack_fd, boot_limit } = *benchmark;
    let ack = UnixStream::from(unsafe { OwnedFd::from_raw_fd(ack_fd) });
    if unsafe { libc::fcntl(ack_fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    SINK.set(BenchmarkSink {
        channel,
        ack: Mutex::new(BufReader::new(ack)),
        origin_ns,
        sent_lost: AtomicU64::new(0),
        wake: Condvar::new(),
        writing: Mutex::new(()),
        state: Mutex::default(),
    })
    .ok()
    .ok_or_else(|| anyhow::anyhow!("benchmark child sink already installed"))?;
    install_benchmark_flight_hooks(BenchmarkFlightHooks {
        origin_ns,
        boot_limit,
        route_hash,
        event: |_, _| {},
        accepted_presents,
        flush: || {},
    })
    .ok()
    .ok_or_else(|| anyhow::anyhow!("benchmark flight hooks already installed"))?;
    jaxe_gpu::d3d12x::on_shader_object_cache_opened(report_shader_object_cache_opened);
    install_benchmark_session_hooks(BenchmarkSessionHooks {
        start_present_sampling: start_run,
        stop_present_sampling: finish_run,
        event: session_event,
    })
    .ok()
    .ok_or_else(|| anyhow::anyhow!("benchmark session hooks already installed"))?;
    install_benchmark_present_id_reader(latest_present_id)
        .ok()
        .ok_or_else(|| anyhow::anyhow!("benchmark present reader already installed"))?;
    jaxe_gpu::vk::on_physical_device_selected(report_physical_device);
    Ok(())
}

fn report_physical_device(vendor: u32, device: u32, name: &str) {
    let Some(sink) = SINK.get() else {
        return;
    };
    sink.channel.send(&Message::BenchmarkGpu {
        vendor,
        device,
        name: name.to_owned(),
    });
}

pub(crate) fn benchmark_title_loaded(info: &jaxe_pe::ImageInfo) -> anyhow::Result<()> {
    let Some(sink) = SINK.get() else {
        return Ok(());
    };
    let codeview = info.codeview.as_ref().map_or_else(
        || "no-codeview".to_owned(),
        jaxe_pe::CodeViewInfo::symbol_key,
    );
    let build_id = format!(
        "pe-{:08x}-{:08x}-{codeview}",
        info.timestamp, info.size_of_image
    );
    sink.channel.write(&Message::BenchmarkTitle { build_id })?;
    Ok(())
}

fn report_shader_object_cache_opened(cache: ShaderObjectCache) {
    sink().channel.send(&Message::BenchmarkCacheOpened { cache });
}

/// Reports the display values the title ended up running with, after its own FSR and
/// aspect-ratio patches decided what the requested settings actually mean.
pub(crate) fn benchmark_display(
    output: [u32; 2],
    render: [u32; 2],
    upscaler: String,
    frame_generation: bool,
) {
    let Some(sink) = SINK.get() else {
        return;
    };
    let upscaler = if let Some((_, quality)) = upscaler.split_once(':') {
        sink.state().fidelityfx = Some((output, render, quality.to_owned()));
        String::new()
    } else {
        upscaler
    };
    sink.channel.send(&Message::BenchmarkDisplay {
        output,
        render,
        upscaler,
        frame_generation,
    });
}

/// Reports whether the title's frame generation is served at runtime: the swapchain can give it up
/// after boot decided the display report's estimate, so the last value before the flush covers the
/// run.
pub(crate) fn benchmark_frame_generation(active: bool) {
    let Some(sink) = SINK.get() else {
        return;
    };
    sink.channel.send(&Message::BenchmarkFrameGeneration { active });
}

fn sink() -> &'static BenchmarkSink {
    SINK.get()
        .expect("benchmark flight hooks require an installed sink")
}

fn next_seq() -> u64 {
    NEXT_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// An outbox entry as the channel carries it: the session-wide frame generation sample goes unwrapped.
fn outbound(run_id: &str, message: Message) -> Message {
    match message {
        Message::BenchmarkFrameGeneration { .. } | Message::BenchmarkDisplay { .. } => message,
        payload => Message::BenchmarkRun { run_id: run_id.into(), payload: Box::new(payload) },
    }
}

/// Takes a batch into the run; its present events wait in the outbox.
fn absorb(run: &mut Producer, batch: Option<PresentSamples>) {
    let Some(batch) = batch else { return };
    run.lost += batch.newly_lost_events;
    run.hud_samples.extend(batch.hud_samples);
    run.hud_sampler_incomplete |= batch.hud_sampler_incomplete;
    run.shown_presents.extend(batch.shown_presents);
    for sample in batch.samples {
        run.presents.push(sample);
        run.unsent.push(Message::BenchmarkEvent { event: sample.into() });
    }
}

impl Producer {
    fn new(id: &str, sampling: bool) -> Self {
        Self {
            id: id.into(),
            sampling,
            generated: None,
            lost: u64::from(!sampling),
            presents: Vec::new(),
            shown_presents: Vec::new(),
            hud_samples: Vec::new(),
            hud_sampler_incomplete: !sampling,
            boundaries: Vec::new(),
            focus_losses: Vec::new(),
            measured: false,
            upscaling: None,
            next_memory: Instant::now(),
            no_present_progress: false,
            unsent: Vec::new(),
        }
    }
}

impl BenchmarkSink {
    fn state(&self) -> std::sync::MutexGuard<'_, SinkState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn elapsed(&self) -> MonotonicNs {
        MonotonicNs(crate::benchmark::cli::now_ns().saturating_sub(self.origin_ns))
    }

    fn write(&self, run: &mut Producer, payload: Message) -> std::io::Result<()> {
        self.channel
            .write(&Message::BenchmarkRun {
                run_id: run.id.clone(),
                payload: Box::new(payload),
            })
            .inspect_err(|_| run.lost += 1)
    }

    fn event(&self, run: &mut Producer, at_ns: MonotonicNs, kind: EventKind) {
        let _ = self.write(
            run,
            Message::BenchmarkEvent {
                event: Event {
                    seq: next_seq(),
                    at_ns,
                    kind,
                },
            },
        );
    }

    fn presents(&self, run: &mut Producer, batch: Option<PresentSamples>) {
        absorb(run, batch);
        for message in std::mem::take(&mut run.unsent) {
            if self.channel.write(&outbound(&run.id, message)).is_err() {
                run.lost += 1;
            }
        }
    }

    /// The write turn, waiting for it after `contended` when another writer holds it.
    fn write_turn(&self, contended: impl FnOnce()) -> std::sync::MutexGuard<'_, ()> {
        self.try_writing().unwrap_or_else(|| {
            contended();
            self.writing.lock().unwrap_or_else(|error| error.into_inner())
        })
    }

    /// The write turn, unless the run's flush has it.
    fn try_writing(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        match self.writing.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// The write turn for a flush, after the pump's batch; `contended` runs before it waits for the pump.
    fn flush_writes(
        &self,
        run: &mut Producer,
        samples: Option<PresentSamples>,
        contended: impl FnOnce(),
    ) -> std::sync::MutexGuard<'_, ()> {
        let writing = self.write_turn(contended);
        run.lost += self.sent_lost.swap(0, Ordering::Relaxed);
        self.presents(run, samples);
        writing
    }

    /// Writes one run's messages without `state`, so the script thread never waits on the channel.
    fn send_unlocked(&self, writing: std::sync::MutexGuard<'_, ()>, run_id: &str, messages: Vec<Message>) {
        let sent = messages.into_iter().map(|message| self.channel.write(&outbound(run_id, message)));
        let lost = sent.filter(Result::is_err).count() as u64;
        self.sent_lost.fetch_add(lost, Ordering::Relaxed);
        drop(writing);
    }

    /// Sends the run's messages while it goes on.
    fn pump(&self) {
        let mut state = self.state();
        while let Some(run) = state.run.as_mut() {
            if run.sampling {
                absorb(run, drain_present_samples(&run.id));
                let batch = stop_sampling(run, jaxe_gpu::frame_generation_running, |id| {
                    try_stop_present_sampling(id, false)
                });
                absorb(run, batch);
            }
            if !run.unsent.is_empty()
                && let Some(writing) = self.try_writing()
            {
                let messages = std::mem::take(&mut run.unsent);
                let id = run.id.clone();
                drop(state);
                self.send_unlocked(writing, &id, messages);
                state = self.state();
            }
            let Some(run) = state.run.as_mut() else { return };
            if run.measured && Instant::now() >= run.next_memory {
                let id = run.id.clone();
                drop(state);
                let sample = Memory::read();
                state = self.state();
                if let Some(run) = state
                    .run
                    .as_mut()
                    .filter(|run| run.id == id && run.measured)
                    && let Some(writing) = self.try_writing()
                {
                    run.next_memory = Instant::now() + Duration::from_secs(1);
                    let message = Message::BenchmarkEvent {
                        event: Event {
                            seq: next_seq(),
                            at_ns: self.elapsed(),
                            kind: EventKind::Resources {
                                ram_bytes: sample.ram,
                                vram_bytes: sample.process_vram,
                            },
                        },
                    };
                    drop(state);
                    self.send_unlocked(writing, &id, vec![message]);
                    state = self.state();
                }
            }
            (state, _) = self
                .wake
                .wait_timeout(state, Duration::from_millis(100))
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

fn route_hash(hash: String) {
    sink().state().next_route = Some(RouteHash(hash));
}

fn benchmark_hud_now() -> u64 {
    sink().elapsed().0
}

fn start_run(run_id: &str, epoch: u64) {
    let sink = sink();
    let mut state = sink.state();
    if state.run.is_some() {
        return;
    }
    NEXT_SEQ.store(1, Ordering::Relaxed);
    let sampling = start_present_sampling(run_id, epoch, sink.origin_ns, next_seq);
    let mut run = Producer::new(run_id, sampling);
    let hash = state.next_route.take();
    // The lap runs without the performance panel, as on Windows.
    let lap = hash
        .as_ref()
        .is_some_and(|hash| hash.0 == jaxe_runtime::script_hook::builtin_benchmark_route_hash());
    jaxe_runtime::hud::start_flight(benchmark_hud_now, if lap { Level::Off } else { Level::Full });
    run.unsent.push(Message::BenchmarkStarted { epoch, hash });
    run.unsent.push(Message::BenchmarkMenu { graphics: crate::benchmark::provenance::MenuGraphics::current() });
    // Sent with the outbox, so the script thread does not write the channel at the run's start.
    run.unsent.push(Message::BenchmarkFrameGeneration { active: jaxe_gpu::frame_generation_running() });
    state.run = Some(run);
    // Without it every message waits for the run's flush.
    if let Err(error) = std::thread::Builder::new().name("benchmark-evidence".into()).spawn(|| sink.pump()) {
        tracing::error!(%error, "could not start the benchmark evidence worker");
    }
}

fn session_event(run_id: &str, at_ns: u64, event: BenchmarkSessionEvent) {
    let sink = sink();
    let mut state = sink.state();
    let SinkState { run, fidelityfx, .. } = &mut *state;
    let Some(run) = run.as_mut().filter(|run| run.id == run_id) else {
        return;
    };
    if matches!(event, BenchmarkSessionEvent::MeasureOpened | BenchmarkSessionEvent::MeasureClosed)
        && let Some((output, render, quality)) = fidelityfx
    {
        use jaxe_gpu::upscaler::Provider;
        let active = jaxe_gpu::upscaler::dispatch();
        let dispatches = jaxe_gpu::external::upscaler_dispatches();
        if matches!(event, BenchmarkSessionEvent::MeasureOpened) {
            run.upscaling = Some((active, dispatches));
        }
        let confirmed = run.upscaling.is_some_and(|(provider, start)| provider == active && dispatches > start);
        let upscaler = match active.provider() {
            _ if !confirmed => String::new(),
            Provider::Fsr3 => format!("fsr3:{quality}"),
            Provider::Fsr4 => format!("fsr4:{quality}"),
            Provider::Dlss => format!("{}:{quality}", active.dlss().tag()),
            Provider::Xess => format!("xess:{quality}"),
            Provider::Unknown => String::new(),
        };
        run.unsent.push(Message::BenchmarkDisplay {
            output: *output,
            render: *render,
            upscaler,
            frame_generation: jaxe_gpu::frame_generation_running(),
        });
    }
    if take_session_event(run, at_ns, event) {
        sink.wake.notify_one();
    }
}

/// Records a script-thread event on the run without writing the channel; true when the pump has work.
fn take_session_event(run: &mut Producer, at_ns: u64, event: BenchmarkSessionEvent) -> bool {
    match event {
        BenchmarkSessionEvent::RunStarted => false,
        BenchmarkSessionEvent::MeasureOpened => {
            run.measured = true;
            true
        }
        BenchmarkSessionEvent::MeasureClosed => {
            run.measured = false;
            if run.sampling {
                begin_present_drain(&run.id);
            }
            run.sampling
        }
        // finish_run stops sampling and the worker sends the last batch.
        BenchmarkSessionEvent::FlightFinished => false,
        BenchmarkSessionEvent::FocusLost { start_ns } => {
            run.focus_losses.push(FocusLoss { start_ns: MonotonicNs(start_ns), end_ns: MonotonicNs(at_ns) });
            false
        }
        BenchmarkSessionEvent::StartupTimedOut => {
            run.unsent.push(Message::BenchmarkStartupTimedOut);
            true
        }
        BenchmarkSessionEvent::Flight(event) => {
            if let Some((segment, started)) = match event {
                BenchmarkFlightEvent::SegmentStarted { segment } => Some((segment, true)),
                BenchmarkFlightEvent::SegmentEnded { segment } => Some((segment, false)),
                _ => None,
            } {
                if matches!(segment, BenchmarkSegment::Measured) {
                    jaxe_gpu::frame::set_benchmark_measured(started);
                    if crate::settings::get().display.ray_regeneration {
                        use jaxe_gpu::external::rr;
                        if started {
                            rr::begin_measurement();
                        } else if !rr::measurement_complete() {
                            tracing::warn!("AMD Ray Regeneration did not cover the measured segment");
                        }
                    }
                }
                run.boundaries.push(SegmentBoundary {
                    segment: match segment {
                        BenchmarkSegment::Warmup => bench_stats::Segment::Warmup,
                        BenchmarkSegment::Measured => bench_stats::Segment::Measured,
                        BenchmarkSegment::Cooldown => bench_stats::Segment::Cooldown,
                    },
                    at_ns,
                    started,
                });
            }
            let kind = match event {
                BenchmarkFlightEvent::SegmentStarted { segment } => EventKind::SegmentStarted {
                    segment: segment_of(segment),
                },
                BenchmarkFlightEvent::SegmentEnded { segment } => EventKind::SegmentEnded {
                    segment: segment_of(segment),
                },
                BenchmarkFlightEvent::CameraRetaken => EventKind::CameraRetaken,
                BenchmarkFlightEvent::RouteAborted => EventKind::RouteAborted,
                BenchmarkFlightEvent::RunEnded { outcome } => {
                    run.no_present_progress =
                        matches!(outcome, BenchmarkRunOutcome::NoPresentProgress { .. });
                    let outcome = match outcome {
                        BenchmarkRunOutcome::Completed
                        | BenchmarkRunOutcome::NoPresentProgress { .. } => RunOutcome::Completed,
                        BenchmarkRunOutcome::Interrupted => RunOutcome::Interrupted,
                    };
                    EventKind::RunEnded { outcome }
                }
            };
            // The script thread never writes the channel: the pump or the run's flush sends it in order.
            run.unsent.push(Message::BenchmarkEvent { event: Event { seq: next_seq(), at_ns: MonotonicNs(at_ns), kind } });
            true
        }
    }
}

/// Stops the run's sampling through `stop`, reading frame generation first: it resumes once sampling stops.
fn stop_sampling(
    run: &mut Producer,
    generation: impl FnOnce() -> bool,
    stop: impl FnOnce(&str) -> Option<PresentSamples>,
) -> Option<PresentSamples> {
    if !run.sampling {
        return None;
    }
    let generated = generation();
    let batch = stop(&run.id)?;
    run.sampling = false;
    run.generated = Some(generated);
    Some(batch)
}

/// The run's last samples and whether frame generation served it, as read when sampling stopped.
fn finish_sampling(
    run: &mut Producer,
    generation: impl Fn() -> bool,
    stop: impl FnOnce(&str) -> Option<PresentSamples>,
) -> (Option<PresentSamples>, bool) {
    let samples = stop_sampling(run, &generation, stop);
    // Sampling that never started never held frame generation back.
    (samples, run.generated.unwrap_or_else(generation))
}

fn segment_of(segment: BenchmarkSegment) -> Segment {
    match segment {
        BenchmarkSegment::Warmup => Segment::Warmup,
        BenchmarkSegment::Measured => Segment::Measured,
        BenchmarkSegment::Cooldown => Segment::Cooldown,
    }
}

fn accepted_presents(start_ns: u64, end_ns: u64) -> u64 {
    let sink = sink();
    let mut state = sink.state();
    let Some(run) = &mut state.run else { return 0 };
    absorb(run, drain_present_samples(&run.id));
    run.presents
        .iter()
        .filter(|sample| {
            sample.outcome == jaxe_gpu::frame::PresentOutcome::Accepted
                && (start_ns..end_ns).contains(&sample.at_ns)
        })
        .count() as u64
}

fn read_ack(ack: &mut BufReader<UnixStream>, key: &str, timeout: Duration) -> io::Result<String> {
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        ack.get_ref().set_read_timeout(Some(remaining))?;
        let bytes = ack.fill_buf()?;
        if bytes.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let newline = bytes.iter().position(|&byte| byte == b'\n');
        let count = newline.map_or(bytes.len(), |index| index + 1);
        if line.len() + count > 64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        line.extend_from_slice(&bytes[..count]);
        ack.consume(count);
        if newline.is_some() {
            let text = std::str::from_utf8(&line[..line.len() - 1])
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if let Some((id, status)) = text.split_once(' ')
                && id == key
            {
                return Ok(status.to_owned());
            }
            line.clear();
        }
    }
}

impl BenchmarkSink {
    fn acknowledgement(&self, key: &str, send: impl FnOnce() -> io::Result<()>) -> io::Result<String> {
        let mut ack = self.ack.lock().unwrap_or_else(|error| error.into_inner());
        send()?;
        read_ack(&mut ack, key, ACK_TIMEOUT)
    }
}

fn finish_run(run_id: &str) {
    let sink = sink();
    let mut state = sink.state();
    let Some(mut run) = state.run.take_if(|run| run.id == run_id) else {
        return;
    };
    let (samples, generated) = finish_sampling(&mut run, jaxe_gpu::frame_generation_running, stop_present_sampling);
    drop(state);
    let hud_changes = jaxe_runtime::hud::finish_flight();
    flush_run(sink, run, samples, &hud_changes, generated);
}

/// Sends what is left of an ended run and waits for the host to save it.
fn flush_run(
    sink: &BenchmarkSink,
    mut run: Producer,
    samples: Option<PresentSamples>,
    hud_changes: &[(u64, Level)],
    generated: bool,
) {
    let writing = sink.flush_writes(&mut run, samples, || {});
    if !run.focus_losses.is_empty() {
        let losses = std::mem::take(&mut run.focus_losses);
        sink.event(&mut run, sink.elapsed(), EventKind::FocusRun { losses });
    }
    if let Some(window) = bench_stats::segment_window(run.boundaries.iter().copied(), bench_stats::Segment::Measured) {
        let levels = measured_hud_levels(hud_changes, window.start_ns, window.end_ns);
        let sampler = (!run.hud_sampler_incomplete).then(|| {
            run.hud_samples.iter().filter_map(|sample| {
                let start_ns = sample.start_ns.max(window.start_ns);
                let end_ns = sample.end_ns.min(window.end_ns);
                (start_ns < end_ns).then_some(HudSamplerSpan { start_ns, end_ns })
            }).collect()
        });
        sink.event(&mut run, sink.elapsed(), EventKind::HudRun { levels, sampler });
        if !run.shown_presents.is_empty() {
            let mut timestamps_ns: Vec<u64> = Vec::new();
            let mut generated_count = 0u64;
            let mut generated_known = true;
            for sp in &run.shown_presents {
                if sp.at_ns >= window.start_ns && sp.at_ns < window.end_ns {
                    timestamps_ns.push(sp.at_ns);
                    match sp.generated {
                        Some(true) => generated_count += 1,
                        Some(false) => {}
                        None => generated_known = false,
                    }
                }
            }
            if !timestamps_ns.is_empty() {
                timestamps_ns.sort_unstable();
                sink.event(&mut run, sink.elapsed(), EventKind::ShownRun {
                    timestamps_ns,
                    generated_count: generated_known.then_some(generated_count),
                });
            }
        }
    }
    benchmark_frame_generation(generated);
    let flush = Message::BenchmarkFlush {
        seq: next_seq(),
        at_ns: sink.elapsed(),
        lost_events: run.lost,
        no_present_progress: run.no_present_progress,
    };
    let reply = sink.acknowledgement(&run.id, || {
        let sent = sink.channel.write(&outbound(&run.id, flush));
        drop(writing);
        sent
    });
    if reply.as_deref().ok() != Some("saved") {
        tracing::warn!(run_id = %run.id, ?reply, "benchmark export not confirmed");
    }
}

struct Memory {
    ram: Option<u64>,
    process_vram: Option<u64>,
}

impl Memory {
    fn read() -> Self {
        Self {
            ram: std::fs::read_to_string("/proc/self/status")
                .ok()
                .and_then(|text| kib(field(&text, "VmRSS:")?)),
            process_vram: card_clients(jaxe_gpu::device_pci_pdev().as_deref()).and_then(|(_, clients)| {
                clients
                    .values()
                    .try_fold(0u64, |total, bytes| total.checked_add((*bytes)?))
            }),
        }
    }
}

/// Whether the card the process holds a node to is the Vulkan device the title runs on. A hybrid
/// host can keep the display iGPU in fdinfo while the title runs on a discrete NVIDIA GPU whose
/// `/dev/nvidia*` nodes carry no `drm-pdev`; the iGPU's sysfs figures are then not this process's.
/// When the Vulkan slot is unknown (the backend is not up) the sysfs card stays the best guess.
fn same_card(card: &str, vulkan: Option<&str>) -> bool {
    vulkan.is_none_or(|vulkan| vulkan == card)
}

fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(name).map(str::trim))
}

fn kib(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let number: u64 = parts.next()?.parse().ok()?;
    match parts.next()? {
        "KiB" | "kB" => number.checked_mul(1024),
        _ => None,
    }
}

/// A character device on the card: a DRM node under `/dev/dri`, or one of the NVIDIA driver's
/// `/dev/nvidia*` nodes. Components are compared as whole path components, so `/dev/driBy` and
/// `/dev/nvidia0` outside `/dev` do not match.
fn is_gpu_node(path: &Path) -> bool {
    let nvidia = path.parent() == Some(Path::new("/dev"))
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("nvidia"));
    path.starts_with("/dev/dri") || nvidia
}

fn card_clients(selected: Option<&str>) -> Option<(String, BTreeMap<String, Option<u64>>)> {
    struct Found {
        pdev: String,
        client: Option<String>,
        bytes: Option<u64>,
    }
    let mut found = Vec::new();
    let dir = Path::new("/proc/self/fd");
    for fd in std::fs::read_dir(dir).ok()?.flatten() {
        let device = match std::fs::read_link(fd.path()) {
            Ok(device) => device,
            Err(_) => continue,
        };
        if !is_gpu_node(&device) {
            continue;
        }
        let info = PathBuf::from("/proc/self/fdinfo").join(fd.file_name());
        let Ok(text) = std::fs::read_to_string(info) else {
            continue;
        };
        let Some(pdev) = field(&text, "drm-pdev:") else {
            continue;
        };
        found.push(Found {
            pdev: pdev.to_owned(),
            client: field(&text, "drm-client-id:").map(str::to_owned),
            bytes: field(&text, "drm-resident-vram:")
                .or_else(|| field(&text, "drm-memory-vram:"))
                .and_then(kib),
        });
    }
    // A hybrid host can hold nodes for several cards; keep the one the title renders on before
    // deciding the card is ambiguous, so a second DRM card does not drop the probe.
    let card = chosen_card(found.iter().map(|entry| entry.pdev.as_str()), selected)?;
    let mut clients = BTreeMap::new();
    for entry in found {
        if entry.pdev != card {
            continue;
        }
        if let Some(client) = entry.client {
            clients
                .entry(client)
                .and_modify(|existing| {
                    *existing = entry.bytes.or(*existing);
                })
                .or_insert(entry.bytes);
        }
    }
    (!clients.is_empty()).then_some((card, clients))
}

/// The one card the process holds nodes to, after dropping any other adapter the selected Vulkan
/// device has ruled out. `None` while more than one remains, or none does.
fn chosen_card<'a>(
    devices: impl Iterator<Item = &'a str>,
    selected: Option<&str>,
) -> Option<String> {
    let cards: BTreeSet<&str> = devices
        .filter(|pdev| same_card(pdev, selected))
        .collect();
    (cards.len() == 1).then(|| cards.into_iter().next().unwrap().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sink writing to `path`, its acknowledgements read from `ack`; it never starts the pump.
    fn file_sink(path: &Path, ack: UnixStream) -> BenchmarkSink {
        BenchmarkSink {
            channel: Box::leak(Box::new(Channel(Mutex::new(File::create(path).expect("channel file"))))),
            ack: Mutex::new(BufReader::new(ack)),
            origin_ns: 0,
            sent_lost: AtomicU64::new(0),
            wake: Condvar::new(),
            writing: Mutex::new(()),
            state: Mutex::default(),
        }
    }

    #[test]
    fn a_flush_waits_for_the_messages_the_pump_is_still_writing() {
        // Arrange: the pump has taken the run's start messages and holds the write turn.
        let dir = tempfile::tempdir().expect("a temporary folder");
        let path = dir.path().join("channel");
        let (ack, _host) = UnixStream::pair().expect("a socket pair");
        let sink = file_sink(&path, ack);
        let mut run = Producer::new("run-1", false);
        run.unsent.push(Message::BenchmarkStartupTimedOut);
        run.unsent.push(Message::BenchmarkFrameGeneration { active: false });
        let writing = sink.try_writing().expect("the write turn");
        let taken = std::mem::take(&mut run.unsent);
        let cooldown = BenchmarkFlightEvent::SegmentEnded { segment: BenchmarkSegment::Cooldown };
        let ended = BenchmarkFlightEvent::RunEnded { outcome: BenchmarkRunOutcome::Completed };

        // Act: the script thread queues the run's end, the flush starts, then the pump writes.
        let woke = take_session_event(&mut run, 10, BenchmarkSessionEvent::Flight(cooldown))
            & take_session_event(&mut run, 11, BenchmarkSessionEvent::Flight(ended));
        let queued = run.unsent.len();
        let (step, steps) = std::sync::mpsc::channel();
        let (first, run) = std::thread::scope(|scope| {
            let flush = scope.spawn(|| {
                let mut run = run;
                let contended = step.clone();
                drop(sink.flush_writes(&mut run, None, move || {
                    contended.send("contended").expect("the test waits");
                }));
                step.send("flushed").expect("the test waits");
                run
            });
            let first = steps.recv().expect("the flush reports a step");
            sink.send_unlocked(writing, "run-1", taken);
            (first, flush.join().expect("the flush"))
        });

        // Assert: the run's end waited in the outbox, and the flush wrote it after the pump's messages.
        assert!(woke, "the pump is woken for the queued events");
        assert_eq!(queued, 2, "the script thread queues the run's end instead of writing it");
        assert_eq!(first, "contended", "the flush waits for the pump's write turn");
        let messages: Vec<Message> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let payload = |k: usize| match &messages[k] {
            Message::BenchmarkRun { run_id, payload } if run_id == "run-1" => payload.as_ref(),
            other => panic!("unexpected message {k}: {other:?}"),
        };
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert_eq!(payload(0), &Message::BenchmarkStartupTimedOut);
        assert_eq!(messages[1], Message::BenchmarkFrameGeneration { active: false });
        for (index, at, kind) in [
            (2, 10, EventKind::SegmentEnded { segment: Segment::Cooldown }),
            (3, 11, EventKind::RunEnded { outcome: RunOutcome::Completed }),
        ] {
            let Message::BenchmarkEvent { event } = payload(index) else { panic!("{messages:?}") };
            assert_eq!(event.at_ns, MonotonicNs(at));
            assert_eq!(event.kind, kind);
        }
        assert_eq!(run.boundaries.len(), 1, "the cooldown end is a boundary");
        assert!(run.unsent.is_empty());
    }

    fn no_samples() -> PresentSamples {
        PresentSamples { samples: Vec::new(), hud_samples: Vec::new(), hud_sampler_incomplete: false, shown_presents: Vec::new(), newly_lost_events: 0 }
    }

    #[test]
    fn frame_generation_is_read_where_sampling_stopped_not_when_the_run_finishes() {
        // Arrange: frame generation was held back when the pump's drain stopped sampling.
        let mut run = Producer::new("run-fg", true);
        let stopped = stop_sampling(&mut run, || false, |_| Some(no_samples()));

        // Act: by the run's finish, cooldown let frame generation resume.
        let (samples, generated) = finish_sampling(&mut run, || true, |_| panic!("sampling already stopped"));

        // Assert
        assert!(stopped.is_some() && samples.is_none());
        assert!(!generated, "the reading from the stop covers the measured run");
    }

    #[test]
    fn a_run_ends_with_its_flush_and_waits_for_the_host_to_answer_it() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let path = dir.path().join("channel");
        let (ack, mut host) = UnixStream::pair().expect("a socket pair");
        host.write_all(b"run-sent saved\nrun-next saved\n").expect("the host answers");
        let sink = file_sink(&path, ack);
        let mut run = Producer::new("run-sent", false);
        run.unsent.push(Message::BenchmarkStartupTimedOut);
        sink.sent_lost.store(2, Ordering::Relaxed);

        flush_run(&sink, run, None, &[], false);

        let sent = std::fs::read_to_string(&path).unwrap();
        let last: Message = serde_json::from_str(sent.lines().last().unwrap()).unwrap();
        let Message::BenchmarkRun { run_id, payload } = last else { panic!("{sent}") };
        assert_eq!(run_id, "run-sent");
        // One for the sampling that never started, two the pump could not write.
        assert!(matches!(*payload, Message::BenchmarkFlush { lost_events: 3, .. }), "{sent}");
        assert_eq!(sent.lines().count(), 2, "{sent}");
        assert_eq!(
            read_ack(&mut sink.ack.lock().unwrap(), "run-next", Duration::from_secs(1)).unwrap(),
            "saved",
            "the run's own answer was taken, and no more"
        );
    }

    #[test]
    fn a_selected_card_is_chosen_before_two_adapters_make_the_probe_ambiguous() {
        let igpu = "0000:00:02.0";
        let dgpu = "0000:03:00.0";
        let cases = [
            ("hybrid, the discrete GPU selected", vec![igpu, dgpu], Some(dgpu), Some(dgpu)),
            ("hybrid, nothing selected", vec![igpu, dgpu], None, None),
            ("only the display card, another selected", vec![igpu], Some(dgpu), None),
            ("single card, nothing selected", vec![igpu], None, Some(igpu)),
        ];
        for (case, devices, selected, want) in cases {
            let got = chosen_card(devices.into_iter(), selected);
            assert_eq!(got.as_deref(), want, "case {case}");
        }
    }

    #[test]
    fn a_card_is_the_selected_one_unless_both_slots_are_known_and_differ() {
        let cases = [
            ("same adapter", "0000:03:00.0", Some("0000:03:00.0"), true),
            ("another adapter", "0000:00:02.0", Some("0000:03:00.0"), false),
            ("the backend is not up", "0000:00:02.0", None, true),
        ];
        for (case, card, vulkan, want) in cases {
            assert_eq!(same_card(card, vulkan), want, "case {case}");
        }
    }

    #[test]
    fn acknowledgement_timeout_cannot_turn_a_late_reply_into_the_next_runs_result() {
        let (mut host, child) = UnixStream::pair().unwrap();
        let mut child = BufReader::new(child);
        host.write_all(b"fixture-1 save").unwrap();

        let error = read_ack(&mut child, "fixture-1", Duration::from_millis(5)).unwrap_err();
        assert!(matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut));

        host.write_all(b"d\nfixture-1 saved\nfixture-2 failed\n").unwrap();
        assert_eq!(read_ack(&mut child, "fixture-2", Duration::from_secs(1)).unwrap(), "failed");
    }

    #[test]
    fn gpu_nodes_are_matched_by_path_component_not_by_string_prefix() {
        let cases = [
            ("nvidia0", "/dev/nvidia0", true),
            ("nvidiactl", "/dev/nvidiactl", true),
            ("render node", "/dev/dri/renderD128", true),
            ("dri directory", "/dev/dri", true),
            ("component prefix", "/dev/driBy", false),
            ("dashed sibling", "/dev/dri-dma", false),
            ("sound node", "/dev/snd/pcmC0D0p", false),
            ("nvidia outside /dev", "/tmp/nvidia0", false),
        ];
        for (name, path, want) in cases {
            assert_eq!(is_gpu_node(Path::new(path)), want, "case {name}");
        }
    }
}
