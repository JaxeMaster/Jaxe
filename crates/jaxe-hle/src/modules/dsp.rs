//! The console's audio DSP (`chad.dll`): streams that convolve blocks of
//! float samples with an impulse response (reverb), or run other block
//! transforms, on a coprocessor.
//!
//! A title connects once with a memory block for the DSP, activates
//! streams, and submits one command per block (gains, an input and an
//! output buffer). Activation hands back a status block whose second word is
//! the ticket of the last completed command and whose fourth is its result;
//! the title checks it one block later and treats a late command as an
//! overrun. Commands complete when submitted here.
//!
//! Mono convolutions of 1024-frame blocks are computed on the CPU ([`conv`]):
//! the only streams the title activates (one wet-only convolution on each
//! channel of its two reverb submixes; four 256-frame mixer blocks make one
//! command, gains 1 and 1, input and output apart). The impulse response is
//! the title's wave asset as stored, in the coprocessor's own layout:
//! 2048-float partitions of interleaved complex bins (a last partition
//! starting with the word 0xFFFFACE1 is a marker, not response), convolved
//! with a ring of the input blocks' spectra. The title's code computes no
//! transform, so the layout is read off the assets, not off the code.
// shortcut: stereo and 512-frame convolutions, and the other block
// transforms, are not computed (the title activates none); their outputs
// are zeros. Two workers handle independent convolutions by default.
// JAXE_DSP_WORKERS=0 keeps work on the submitting mixer thread.
// With workers, the input is copied at submission and computed on an
// audio thread ([`super::audio::sound_worker`]), and
// the status block says it completed once its output is written, as the
// coprocessor runs it beside the title. The title looks one block later
// (21 ms at 1024 frames), and the computation takes a fraction of that; on
// the mixer thread it delays every block the title mixes after it.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

const CONVOLUTION: u32 = 1;
/// Option bits that need a stereo stream, and one convolution refuses.
const STEREO_OPTIONS: u32 = 2 | 8;
const NOT_FOR_CONVOLUTION: u32 = 4;

pub struct Dsp {
    max_streams: u32,
    active: Mutex<u32>,
}

/// What activation describes.
#[repr(C, packed)]
pub struct StreamDesc {
    kind: u32,
    options: u32,
    frames: u32,
    channels: u32,
    ir_floats: u32,
    ir: *const f32,
}

/// The status block a stream's owner polls.
#[repr(C)]
pub struct Status {
    submitted: AtomicU32,
    completed: AtomicU32,
    reserved: u32,
    result: AtomicI32,
}

pub struct Stream {
    worker: usize,
    dsp: *mut Dsp,
    frames: u32,
    channels: u32,
    status: Box<Status>,
    /// A mono convolution of 1024-frame blocks, computed here ([`conv`]);
    /// `None` for every other stream, whose output is silence.
    // Only the assigned worker mutates convolution history. Submission may
    // inspect stream metadata while a previous command is still running.
    conv: Option<Mutex<conv::Prepared>>,
    submit: Mutex<()>,
    /// Commands handed to the DSP thread and not yet computed
    /// (`JAXE_DSP_THREAD`); deactivation waits for them.
    pending: AtomicU32,
}

/// A convolution for the DSP thread: its input as submitted, where its
/// output goes, and its ticket.
struct Job {
    stream: *mut Stream,
    input: Box<[f32; conv::BLOCK]>,
    gains: [f32; 2],
    output: *mut f32,
    ticket: u32,
}

// SAFETY: the stream outlives its jobs (`XDspDeactivate` waits for them);
// only the DSP thread touches its convolver and writes its completion while
// any is pending; the output buffer is the title's, which it reads one block
// later, after the status says the command completed.
unsafe impl Send for Job {}

fn parse_dsp_thread(value: Option<&str>) -> bool {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_some_and(|n| n != 0)
}

// Streams are permanently striped across FIFO workers. Never run two
// commands for the same impulse response concurrently.
fn worker_count(value: Option<&str>, legacy: Option<&str>) -> usize {
    value
        .and_then(|s| s.trim().parse::<usize>().ok())
        .map(|n| n.min(8))
        .unwrap_or_else(|| legacy.map_or(2, |v| usize::from(parse_dsp_thread(Some(v)))))
}

fn dsp_thread(worker: usize) -> Option<&'static mpsc::Sender<Job>> {
    static THREADS: OnceLock<Vec<mpsc::Sender<Job>>> = OnceLock::new();
    let pool = THREADS.get_or_init(|| {
        let count = std::env::var("JAXE_DSP_WORKERS").ok();
        let mut legacy = super::audio::sound_switch("DSP_THREAD");
        if count.is_none() {
            legacy = super::audio::trial_worker("dsp", legacy);
        }
        let n = worker_count(count.as_deref(), legacy.as_deref());
        let mut pool = Vec::new();
        for index in 0..n {
            let (send, receive) = mpsc::channel::<Job>();
            if std::thread::Builder::new()
                .name(format!("jaxe audio DSP {index}"))
                .spawn(move || {
                    super::audio::sound_worker("audio DSP (reverb)");
                    for job in receive {
                        compute(job);
                    }
                })
                .is_err()
            {
                break;
            }
            pool.push(send);
        }
        tracing::info!(workers = pool.len(), "audio convolution pool");
        pool
    });
    (!pool.is_empty()).then(|| &pool[worker % pool.len()])
}

#[test]
#[ignore = "isolated 4C/8T process with optional support pack"]
fn support_dsp_preserves_explicit_worker_choices() {
    assert_eq!(jaxe_gpu::work::visible_processors(), Some(8));
    assert_eq!(super::placement::fast_core_count(), Some(4));
    let count = std::env::var("JAXE_DSP_WORKERS").ok();
    let legacy = super::audio::sound_switch("DSP_THREAD");
    let expected = if count.is_none() && legacy.is_none() {
        if jaxe_core::support::requested("dsp") { 1 } else { 2 }
    } else {
        worker_count(count.as_deref(), legacy.as_deref())
    };
    let first = dsp_thread(0);
    eprintln!("expected reverb workers={expected}");
    if expected == 0 {
        assert!(first.is_none());
    } else {
        let first = first.unwrap();
        for i in 1..expected {
            assert!(!std::ptr::eq(first, dsp_thread(i).unwrap()));
        }
        assert!(std::ptr::eq(first, dsp_thread(expected).unwrap()));
    }
}

#[test]
fn dsp_workers_default_to_two_and_keep_explicit_legacy_choices() {
    assert_eq!(worker_count(None, None), 2);
    assert_eq!(worker_count(None, Some("0")), 0);
    assert_eq!(worker_count(None, Some("1")), 1);
    assert_eq!(worker_count(Some("0"), Some("1")), 0);
    assert_eq!(worker_count(Some("4"), Some("0")), 4);
    assert_eq!(worker_count(Some("90"), None), 8);
}

/// Computes a job on the DSP thread and marks its command completed.
fn compute(job: Job) {
    // SAFETY: see `Job`.
    let stream = unsafe { &*job.stream };
    if let Some(c) = stream.conv.as_ref() {
        // SAFETY: the title's output buffer holds one block of the stream.
        let output = unsafe { std::slice::from_raw_parts_mut(job.output, conv::BLOCK) };
        c.lock()
            .unwrap_or_else(|e| e.into_inner())
            .process(&job.input, job.gains, output);
    }
    complete(&stream.status, job.ticket);
    stream.pending.fetch_sub(1, Ordering::Release);
}

/// Says command `ticket` completed, after its output.
fn complete(status: &Status, ticket: u32) {
    status.result.store(S_OK, Ordering::Relaxed);
    status.completed.store(ticket, Ordering::Release);
}

/// CPU convolution of mono 1024-frame blocks with a partitioned
/// frequency-domain impulse response.
pub mod conv {
    use std::sync::OnceLock;

    /// Frames in one block.
    pub const BLOCK: usize = 1024;
    /// The transform's size, and the floats in one impulse response
    /// partition (bins 0..1024, interleaved re/im).
    const N: usize = 2 * BLOCK;
    /// The first word of a trailing partition that is not response.
    const MARKER: u32 = 0xFFFF_ACE1;

    type C = (f32, f32);

    struct Fft {
        /// `(cos, sin)` of 2πk/N for k in 0..N/2.
        twiddles: Vec<C>,
        reversed: Vec<u32>,
    }

    fn fft() -> &'static Fft {
        static FFT: OnceLock<Fft> = OnceLock::new();
        FFT.get_or_init(|| {
            let bits = N.trailing_zeros();
            Fft {
                twiddles: (0..N / 2)
                    .map(|k| {
                        let a = 2.0 * std::f64::consts::PI * k as f64 / N as f64;
                        (a.cos() as f32, a.sin() as f32)
                    })
                    .collect(),
                reversed: (0..N as u32)
                    .map(|i| i.reverse_bits() >> (32 - bits))
                    .collect(),
            }
        })
    }

    impl Fft {
        /// In place, unnormalized: forward with e^(-2πi kn/N), inverse
        /// with e^(+2πi kn/N).
        fn run(&self, buf: &mut [C], inverse: bool) {
            for i in 0..N {
                let j = self.reversed[i] as usize;
                if i < j {
                    buf.swap(i, j);
                }
            }
            let mut len = 2;
            while len <= N {
                let half = len / 2;
                let step = N / len;
                for start in (0..N).step_by(len) {
                    for j in 0..half {
                        let (c, s) = self.twiddles[j * step];
                        let (wr, wi) = if inverse { (c, s) } else { (c, -s) };
                        let (br, bi) = buf[start + j + half];
                        let t = (br * wr - bi * wi, br * wi + bi * wr);
                        let a = buf[start + j];
                        buf[start + j] = (a.0 + t.0, a.1 + t.1);
                        buf[start + j + half] = (a.0 - t.0, a.1 - t.1);
                    }
                }
                len *= 2;
            }
        }
    }

    fn accumulate_scalar(acc: &mut [f32], x: &[f32], h: &[f32]) {
        for ((a, x), h) in acc
            .chunks_exact_mut(2)
            .zip(x.chunks_exact(2))
            .zip(h.chunks_exact(2))
        {
            a[0] += x[0] * h[0] - x[1] * h[1];
            a[1] += x[0] * h[1] + x[1] * h[0];
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn accumulate_fma(acc: &mut [f32], x: &[f32], h: &[f32]) {
        use std::arch::x86_64::*;
        // All three spectra have N floats, interleaved real/imaginary.
        const { assert!(N.is_multiple_of(8)) }
        for ((a, x), h) in acc
            .chunks_exact_mut(8)
            .zip(x.chunks_exact(8))
            .zip(h.chunks_exact(8))
        {
            // SAFETY: Each chunk holds eight floats. No alignment is required.
            unsafe {
                let x = _mm256_loadu_ps(x.as_ptr());
                let h = _mm256_loadu_ps(h.as_ptr());
                let imag = _mm256_mul_ps(_mm256_movehdup_ps(x), _mm256_permute_ps::<0xb1>(h));
                // Subtract in the real lanes and add in the imaginary lanes.
                let product = _mm256_fmaddsub_ps(_mm256_moveldup_ps(x), h, imag);
                _mm256_storeu_ps(
                    a.as_mut_ptr(),
                    _mm256_add_ps(_mm256_loadu_ps(a.as_ptr()), product),
                );
            }
        }
    }

    // Only the immutable spectra are shared. Each stream has its own ring and cursor.
    fn share(ir: &[f32]) -> std::sync::Arc<[f32]> {
        use std::sync::{Arc, Mutex};
        static CACHE: OnceLock<Mutex<Vec<Arc<[f32]>>>> = OnceLock::new();
        let mut cache = CACHE
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache.iter().find(|x| {
            x.len() == ir.len() && x.iter().zip(ir).all(|(a, b)| a.to_bits() == b.to_bits())
        }) {
            return hit.clone();
        }
        let stored: Arc<[f32]> = Arc::from(ir);
        if ir.len() <= 1 << 20 {
            if cache.len() >= 8 {
                cache.remove(0);
            }
            cache.push(stored.clone());
        }
        stored
    }

    pub enum Prepared {
        Ready(Convolver),
        Waiting(std::sync::mpsc::Receiver<Convolver>),
    }
    impl Prepared {
        pub fn new(ir: &[f32]) -> Option<Self> {
            use std::sync::mpsc::{self, Sender, SyncSender};
            type Work = (Vec<f32>, Sender<Convolver>);
            static TX: OnceLock<Option<SyncSender<Work>>> = OnceLock::new();
            if ir.len() < N || (ir.len() / N == 1 && ir[0].to_bits() == MARKER) {
                return None;
            }
            if ir.len() <= 1 << 20 && jaxe_core::config::frame_feature("JAXE_DSP_PREP") {
                let worker = TX.get_or_init(|| {
                    let (tx, rx) = mpsc::sync_channel::<Work>(8);
                    std::thread::Builder::new()
                        .name("jaxe-dsp-prep".into())
                        .spawn(move || {
                            while let Ok((data, reply)) = rx.recv() {
                                if let Some(filter) = Convolver::new(&data) {
                                    let _ = reply.send(filter);
                                }
                            }
                        })
                        .ok()
                        .map(|_| tx)
                });
                let (tx, rx) = mpsc::channel();
                if let Some(worker) = worker
                    && worker.try_send((ir.to_vec(), tx)).is_ok()
                {
                    static FIRST: std::sync::Once = std::sync::Once::new();
                    FIRST.call_once(|| tracing::info!("asynchronous DSP initialization queued"));
                    return Some(Self::Waiting(rx));
                }
            }
            Convolver::new(ir).map(Self::Ready)
        }
        pub fn process(&mut self, input: &[f32; BLOCK], gains: [f32; 2], output: &mut [f32]) {
            if let Self::Waiting(rx) = self {
                let Ok(c) = rx.recv() else {
                    output.fill(0.0);
                    return;
                };
                *self = Self::Ready(c);
            }
            if let Self::Ready(c) = self {
                c.process(input, gains, output);
            }
        }
    }

    #[test]
    fn identical_spectra_reuse_storage_without_sharing_history() {
        let a = Convolver::new(&[1.; N]).unwrap();
        let b = Convolver::new(&[1.; N]).unwrap();
        assert!(std::sync::Arc::ptr_eq(&a.ir, &b.ir));
        assert_ne!(a.ring.as_ptr(), b.ring.as_ptr());
    }

    #[test]
    fn prepared_filter_preserves_first_block_and_rejects_empty_response() {
        assert!(Prepared::new(&[]).is_none());
        let ir = [0.25; N];
        let mut prepared = Prepared::new(&ir).unwrap();
        let mut reference = Convolver::new(&ir).unwrap();
        let mut actual = vec![0.0; BLOCK * 2];
        let mut expected = actual.clone();
        let input = [0.125; BLOCK];
        for _ in 0..3 {
            prepared.process(&input, [0.2, 1.0], &mut actual);
            reference.process(&input, [0.2, 1.0], &mut expected);
            assert_eq!(actual, expected);
        }
    }

    pub struct Convolver {
        /// The response's partitions, `N` floats each.
        ir: std::sync::Arc<[f32]>,
        /// The last `partitions` input spectra (bins 0..1024, interleaved),
        /// the newest at `pos`.
        ring: Vec<f32>,
        pos: usize,
        partitions: usize,
        work: Vec<C>,
        acc: Vec<f32>,
        #[cfg(target_arch = "x86_64")]
        use_fma: bool,
    }

    impl Convolver {
        /// From the title's impulse response; `None` if it holds no whole
        /// partition of response.
        pub fn new(ir: &[f32]) -> Option<Self> {
            let mut partitions = ir.len() / N;
            if partitions > 0 && ir[(partitions - 1) * N].to_bits() == MARKER {
                partitions -= 1;
            }
            (partitions > 0).then(|| Self {
                ir: share(&ir[..partitions * N]),
                ring: vec![0.0; partitions * N],
                pos: 0,
                partitions,
                work: vec![(0.0, 0.0); N],
                acc: vec![0.0; N],
                #[cfg(target_arch = "x86_64")]
                use_fma: is_x86_feature_detected!("avx2")
                    && is_x86_feature_detected!("fma")
                    && std::env::var_os("JAXE_DSP_FMA").is_none_or(|v| v != "0"),
            })
        }

        /// One block: `output` is the convolution's newest 1024 samples,
        /// scaled by the gain ramping from `gains[0]` to `gains[1]`.
        pub fn process(&mut self, input: &[f32; BLOCK], gains: [f32; 2], output: &mut [f32]) {
            let fft = fft();
            let work = &mut self.work;
            for (w, &x) in work[..BLOCK].iter_mut().zip(input) {
                *w = (x, 0.0);
            }
            work[BLOCK..].fill((0.0, 0.0));
            fft.run(work, false);
            let slot = &mut self.ring[self.pos * N..][..N];
            for (b, &(re, im)) in work[..BLOCK].iter().enumerate() {
                slot[2 * b] = re;
                slot[2 * b + 1] = im;
            }

            self.acc.fill(0.0);
            for k in 0..self.partitions {
                let t = (self.pos + self.partitions - k) % self.partitions;
                let x = &self.ring[t * N..][..N];
                let h = &self.ir[k * N..][..N];
                #[cfg(target_arch = "x86_64")]
                if self.use_fma {
                    // SAFETY: new checked both CPU features.
                    unsafe { accumulate_fma(&mut self.acc, x, h) };
                    continue;
                }
                accumulate_scalar(&mut self.acc, x, h);
            }

            for (bin, pair) in work[..BLOCK].iter_mut().zip(self.acc.chunks_exact(2)) {
                *bin = (pair[0], pair[1]);
            }
            work[BLOCK] = (0.0, 0.0);
            for b in 1..BLOCK {
                let (re, im) = work[b];
                work[N - b] = (re, -im);
            }
            fft.run(work, true);

            let scale = 2.0 / N as f32;
            let [g0, g1] = gains;
            for (i, out) in output[..BLOCK].iter_mut().enumerate() {
                let g = g0 + (g1 - g0) * i as f32 / BLOCK as f32;
                *out = work[BLOCK + i].0 * scale * g;
            }
            self.pos = (self.pos + 1) % self.partitions;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn complex_product_accumulates_real_and_imaginary_parts() {
            let x = [2.0, 3.0].repeat(BLOCK);
            let h = [5.0, 7.0].repeat(BLOCK);
            let mut acc = vec![1.0; N];
            accumulate_scalar(&mut acc, &x, &h);
            assert_eq!(acc, [-10.0, 30.0].repeat(BLOCK));
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
                // SAFETY: Both features were detected above.
                unsafe { accumulate_fma(&mut acc, &x, &h) };
                assert_eq!(acc, [-21.0, 59.0].repeat(BLOCK));
            }
        }

        #[cfg(target_arch = "x86_64")]
        #[test]
        fn fma_matches_scalar_across_ring_wraps_and_gain_ramps() {
            if !(is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
                return;
            }
            let mut seed = 1234u32;
            let mut sample = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as i32 as f32 / i32::MAX as f32 * 0.25
            };
            let ir: Vec<_> = (0..7 * N).map(|_| sample()).collect();
            let mut reference = Convolver::new(&ir).unwrap();
            reference.use_fma = false;
            let mut simd = Convolver::new(&ir).unwrap();
            simd.use_fma = true;
            for _ in 0..17 {
                let input = std::array::from_fn(|_| sample());
                let mut expected = [0.0; BLOCK];
                let mut actual = [0.0; BLOCK];
                reference.process(&input, [0.2, 1.0], &mut expected);
                simd.process(&input, [0.2, 1.0], &mut actual);
                for (a, b) in actual.into_iter().zip(expected) {
                    assert!((a - b).abs() < 1e-6, "{a} vs {b}");
                }
            }
        }
    }
}

/// One block of work.
#[repr(C)]
pub struct Command {
    gains: [f32; 2],
    input: *const f32,
    output: *mut f32,
    reserved: u64,
}

pub extern "system" fn XDspConnectWithMaximumStreamLimit(
    base: *mut c_void,
    base_length: u32,
    ir_seconds: u32,
    max_streams: u32,
    max_channels: u32,
    out: *mut *mut Dsp,
) -> HRESULT {
    if base.is_null()
        || !(0x1_0000..=0x1F40_0000).contains(&base_length)
        || ir_seconds > 0x80
        || max_streams > 0x100
        || max_channels > 2
    {
        return E_INVALIDARG;
    }
    if out.is_null() {
        return E_POINTER;
    }
    tracing::debug!(
        base_length,
        ir_seconds,
        max_streams,
        max_channels,
        "audio DSP: connected"
    );
    let dsp = Box::new(Dsp {
        max_streams,
        active: Mutex::new(0),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(dsp)) };
    S_OK
}

pub extern "system" fn XDspDisconnect(dsp: *mut Dsp) -> HRESULT {
    if dsp.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspConnectWithMaximumStreamLimit`; disconnected
    // once, after its streams.
    drop(unsafe { Box::from_raw(dsp) });
    S_OK
}

fn valid(desc: &StreamDesc) -> bool {
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    let shape = if kind == CONVOLUTION {
        (1..=2).contains(&channels)
            && matches!(frames, 0x200 | 0x400)
            && options & NOT_FOR_CONVOLUTION == 0
    } else {
        channels == 1 && matches!(frames, 0x200 | 0x400 | 0x800)
    };
    shape && (options & STEREO_OPTIONS == 0 || channels == 2)
}

pub extern "system" fn XDspActivate(
    dsp: *mut Dsp,
    desc: *const StreamDesc,
    status: *mut *const Status,
    stream: *mut *mut Stream,
) -> HRESULT {
    if status.is_null() || stream.is_null() {
        return E_POINTER;
    }
    if dsp.is_null() || desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes its description.
    let desc = unsafe { &*desc };
    if !valid(desc) {
        return E_INVALIDARG;
    }
    let (kind, options, frames, channels) = (desc.kind, desc.options, desc.frames, desc.channels);
    tracing::trace!(
        kind,
        options,
        frames,
        channels,
        "audio DSP stream: activated"
    );
    {
        // SAFETY: a connection from `XDspConnectWithMaximumStreamLimit`.
        let dsp = unsafe { &*dsp };
        let mut active = dsp.active.lock().unwrap_or_else(|e| e.into_inner());
        if *active >= dsp.max_streams {
            return E_OUTOFMEMORY;
        }
        *active += 1;
    }
    let conv = if kind == CONVOLUTION && channels == 1 && frames == conv::BLOCK as u32 {
        let (ir, ir_floats) = (desc.ir, desc.ir_floats);
        // SAFETY: the title's impulse response, `ir_floats` floats, read
        // (copied) here at activation as the hardware takes it.
        let ir = (!ir.is_null() && ir_floats != 0)
            .then(|| unsafe { std::slice::from_raw_parts(ir, ir_floats as usize) });
        ir.and_then(conv::Prepared::new)
    } else {
        None
    };
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let new = Box::new(Stream {
        worker: if conv.is_some() {
            NEXT.fetch_add(1, Ordering::Relaxed) as usize
        } else {
            0
        },
        dsp,
        conv: conv.map(Mutex::new),
        submit: Mutex::new(()),
        pending: AtomicU32::new(0),
        frames: desc.frames,
        channels: desc.channels,
        status: Box::new(Status {
            submitted: AtomicU32::new(0),
            completed: AtomicU32::new(0),
            reserved: 0,
            result: AtomicI32::new(S_OK),
        }),
    });
    // SAFETY: checked non-null.
    unsafe {
        status.write(&*new.status);
        stream.write(Box::into_raw(new));
    }
    S_OK
}

pub extern "system" fn XDspDeactivate(stream: *mut Stream) -> HRESULT {
    if stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: made by `XDspActivate`; deactivated once.
    // Wait with shared access. Only take exclusive ownership after the
    // worker has released its last reference.
    while unsafe { &*stream }.pending.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    // SAFETY: deactivation owns the stream after all submitted jobs have drained.
    let stream = unsafe { Box::from_raw(stream) };
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
}

// Only the wet return goes through these mono DSP streams. The dry path
// remains in the mixer. Keep the stream, command tickets and completion order.
fn bypass_reverb() -> bool {
    static BYPASS: OnceLock<bool> = OnceLock::new();
    *BYPASS.get_or_init(|| std::env::var("JAXE_REVERB_BYPASS").as_deref() == Ok("1"))
}

/// Completes the command at once: a mono 1024-frame convolution's output is
/// computed ([`conv`]); any other stream's is silence.
pub extern "system" fn XDspSubmitCommand(
    stream: *mut Stream,
    command: *const Command,
    ticket: *mut u32,
) -> HRESULT {
    if stream.is_null() || command.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a stream from `XDspActivate`, the title's command.
    let raw = stream;
    let (stream, command) = unsafe { (&*stream, &*command) };
    let _submit = stream.submit.lock().unwrap_or_else(|e| e.into_inner());
    let next = stream
        .status
        .submitted
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1);
    let bypass = stream.conv.is_some() && bypass_reverb();
    if !bypass
        && stream.conv.is_some()
        && !command.output.is_null()
        && !command.input.is_null()
        && let Some(thread) = dsp_thread(stream.worker)
    {
        // SAFETY: the title's input holds one block of the stream (1024 mono frames).
        let input = Box::new(unsafe { command.input.cast::<[f32; conv::BLOCK]>().read() });
        stream.pending.fetch_add(1, Ordering::AcqRel);
        let job = Job {
            stream: raw,
            input,
            gains: command.gains,
            output: command.output,
            ticket: next,
        };
        if let Err(mpsc::SendError(job)) = thread.send(job) {
            compute(job);
        }
        if !ticket.is_null() {
            // SAFETY: optional out parameter.
            unsafe { ticket.write(next) };
        }
        return S_OK;
    }
    // A synchronous silence command cannot overtake earlier queued work.
    while stream.pending.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    if !command.output.is_null() {
        if let (Some(c), false) = (stream.conv.as_ref(), bypass || command.input.is_null()) {
            // SAFETY: the title's input and output buffers each hold one
            // block of the stream (1024 mono frames) and are apart.
            let (input, output) = unsafe {
                (
                    &*command.input.cast::<[f32; conv::BLOCK]>(),
                    std::slice::from_raw_parts_mut(command.output, conv::BLOCK),
                )
            };
            c.lock()
                .unwrap_or_else(|e| e.into_inner())
                .process(input, command.gains, output);
        } else {
            let samples = (stream.frames * stream.channels) as usize;
            // SAFETY: the title's output buffer holds one block of the stream.
            unsafe { std::ptr::write_bytes(command.output, 0, samples) };
        }
    }
    complete(&stream.status, next);
    if !ticket.is_null() {
        // SAFETY: optional out parameter.
        unsafe { ticket.write(next) };
    }
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dsp",
        dlls: &["chad.dll"],
        exports: vec![
            hle_export!(XDspConnectWithMaximumStreamLimit),
            hle_export!(XDspDisconnect),
            hle_export!(XDspActivate),
            hle_export!(XDspDeactivate),
            hle_export!(XDspSubmitCommand),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `JAXE_DSP_THREAD`: on for a non-zero number.
    #[test]
    fn dsp_thread_parse() {
        assert!(!parse_dsp_thread(None));
        assert!(!parse_dsp_thread(Some("0")));
        assert!(!parse_dsp_thread(Some("yes")));
        assert!(parse_dsp_thread(Some(" 1 ")));
    }

    /// A job computed on the DSP thread marks its command completed and
    /// is no longer pending.
    #[test]
    fn job_completes_its_command() {
        let mut stream = Box::new(Stream {
            worker: 0,
            dsp: std::ptr::null_mut(),
            frames: conv::BLOCK as u32,
            channels: 1,
            status: Box::new(Status {
                submitted: AtomicU32::new(1),
                completed: AtomicU32::new(0),
                reserved: 0,
                result: AtomicI32::new(E_INVALIDARG),
            }),
            conv: None,
            submit: Mutex::new(()),
            pending: AtomicU32::new(1),
        });
        let mut output = vec![1.0f32; conv::BLOCK];
        compute(Job {
            stream: &mut *stream,
            input: Box::new([0.0; conv::BLOCK]),
            gains: [1.0, 1.0],
            output: output.as_mut_ptr(),
            ticket: 1,
        });
        assert_eq!(stream.status.completed.load(Ordering::Acquire), 1);
        assert_eq!(stream.status.result.load(Ordering::Relaxed), S_OK);
        assert_eq!(std::mem::size_of::<Status>(), 16);
        assert_eq!(stream.pending.load(Ordering::Acquire), 0);
    }
}

#[test]
fn separate_streams_keep_ordered_tickets_and_drain_on_deactivate() {
    // Use a clean OnceLock without changing other tests' process environment.
    if std::env::var_os("JAXE_TEST_STREAM_PAIR").is_none() {
        for bypass in ["0","1"] {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .env("JAXE_REVERB_BYPASS", bypass)
            .env("JAXE_TEST_STREAM_PAIR", "1")
            .env_remove("JAXE_DSP_WORKERS")
            .env_remove("JAXE_DSP_THREAD")
            .env_remove("DSP_THREAD")
            .arg("separate_streams_keep_ordered_tickets_and_drain_on_deactivate")
            .status()
            .unwrap();
        assert!(child.success());
        }
        return;
    }
    let mut dsp = Dsp {
        max_streams: 2,
        active: Mutex::new(0),
    };
    let ir = [0.25f32; conv::BLOCK * 2];
    let desc = StreamDesc {
        kind: CONVOLUTION,
        options: 0,
        frames: conv::BLOCK as u32,
        channels: 1,
        ir_floats: ir.len() as u32,
        ir: ir.as_ptr(),
    };
    let mut streams = [std::ptr::null_mut(); 2];
    let mut status = [std::ptr::null(); 2];
    for i in 0..2 {
        assert_eq!(
            XDspActivate(&mut dsp, &desc, &mut status[i], &mut streams[i]),
            S_OK
        );
    }
    assert!(!std::ptr::eq(
        dsp_thread(0).unwrap(),
        dsp_thread(1).unwrap()
    ));
    let mut output = vec![[[1.0; conv::BLOCK]; 2]; 8];
    let mut expected = output.clone();
    let mut reference = [
        conv::Prepared::new(&ir).unwrap(),
        conv::Prepared::new(&ir).unwrap(),
    ];
    for (n, blocks) in output.iter_mut().enumerate() {
        for i in 0..2 {
            let input = [0.1 * (n + i + 1) as f32; conv::BLOCK];
            let gains = [0.2, 1.0];
            reference[i].process(&input, gains, &mut expected[n][i]);
            let command = Command {
                gains,
                input: input.as_ptr(),
                output: blocks[i].as_mut_ptr(),
                reserved: 0,
            };
            let mut ticket = 0;
            assert_eq!(XDspSubmitCommand(streams[i], &command, &mut ticket), S_OK);
            assert_eq!(ticket, n as u32 + 1);
        }
    }
    for stream in streams {
        assert_eq!(XDspDeactivate(stream), S_OK);
    }
    assert_eq!(*dsp.active.lock().unwrap(), 0);
    assert!(expected[1][0].iter().any(|v| v.abs() > 0.00001));
    if std::env::var("JAXE_REVERB_BYPASS").as_deref() == Ok("1") {
        assert!(output.iter().flatten().flatten().all(|&x| x == 0.0));
    } else {
        assert_eq!(expected, output);
    }
}
