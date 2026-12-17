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
// are zeros. A command is computed where it is submitted, on the title's
// mixer thread, unless `JAXE_DSP_THREAD=1` (also read as `DSP_THREAD=1`)
// is set: then a convolution's input is copied when it is submitted and
// computed on a sound thread of ours ([`super::audio::sound_worker`]), and
// the status block says it completed once its output is written, as the
// coprocessor runs it beside the title. The title looks one block later
// (21 ms at 1024 frames), and the computation takes a fraction of that; on
// the mixer thread it delays every block the title mixes after it.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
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
    submitted: u32,
    completed: u32,
    reserved: u32,
    result: HRESULT,
}

pub struct Stream {
    dsp: *mut Dsp,
    frames: u32,
    channels: u32,
    status: Box<Status>,
    /// A mono convolution of 1024-frame blocks, computed here ([`conv`]);
    /// `None` for every other stream, whose output is silence.
    conv: Option<conv::Convolver>,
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

/// `JAXE_DSP_THREAD=1` (or `DSP_THREAD=1`): convolutions on a thread of
/// ours.
fn dsp_thread_on() -> bool {
    parse_dsp_thread(super::audio::sound_switch("DSP_THREAD").as_deref())
}

fn parse_dsp_thread(value: Option<&str>) -> bool {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_some_and(|n| n != 0)
}

/// The DSP thread, started on the first convolution submitted; `None`
/// without `JAXE_DSP_THREAD`, or where it did not start.
fn dsp_thread() -> Option<&'static mpsc::Sender<Job>> {
    static THREAD: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
    THREAD
        .get_or_init(|| {
            if !dsp_thread_on() {
                return None;
            }
            let (send, receive) = mpsc::channel::<Job>();
            let started = std::thread::Builder::new()
                .name("jaxe audio DSP".into())
                .spawn(move || {
                    super::audio::sound_worker("audio DSP (reverb)");
                    for job in receive {
                        compute(job);
                    }
                });
            match started {
                Ok(_) => {
                    tracing::info!(
                        "audio DSP: convolutions run on a sound thread of ours, beside the title's mixer (JAXE_DSP_THREAD)"
                    );
                    Some(send)
                }
                Err(error) => {
                    tracing::warn!(%error, "audio DSP: the thread did not start; convolutions run on the title's mixer thread");
                    None
                }
            }
        })
        .as_ref()
}

/// Computes a job on the DSP thread and marks its command completed.
fn compute(job: Job) {
    // SAFETY: see `Job`.
    let stream = unsafe { &mut *job.stream };
    if let Some(c) = stream.conv.as_mut() {
        // SAFETY: the title's output buffer holds one block of the stream.
        let output = unsafe { std::slice::from_raw_parts_mut(job.output, conv::BLOCK) };
        c.process(&job.input, job.gains, output);
    }
    complete(&mut stream.status, job.ticket);
    stream.pending.fetch_sub(1, Ordering::Release);
}

/// Says command `ticket` completed, after its output.
fn complete(status: &mut Status, ticket: u32) {
    std::sync::atomic::fence(Ordering::Release);
    // SAFETY: the status block is read by title code on other threads.
    unsafe {
        std::ptr::write_volatile(&mut status.result, S_OK);
        std::ptr::write_volatile(&mut status.completed, ticket);
    }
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

    pub struct Convolver {
        /// The response's partitions, `N` floats each.
        ir: Vec<f32>,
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
                ir: ir[..partitions * N].to_vec(),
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
        ir.and_then(conv::Convolver::new)
    } else {
        None
    };
    let new = Box::new(Stream {
        dsp,
        conv,
        pending: AtomicU32::new(0),
        frames: desc.frames,
        channels: desc.channels,
        status: Box::new(Status {
            submitted: 0,
            completed: 0,
            reserved: 0,
            result: S_OK,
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
    let stream = unsafe { Box::from_raw(stream) };
    // The DSP thread may still be computing its last command.
    while stream.pending.load(Ordering::Acquire) != 0 {
        std::thread::yield_now();
    }
    // SAFETY: the connection outlives its streams.
    let dsp = unsafe { &*stream.dsp };
    *dsp.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    S_OK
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
    let (stream, command) = unsafe { (&mut *stream, &*command) };
    if stream.conv.is_some()
        && !command.output.is_null()
        && !command.input.is_null()
        && let Some(thread) = dsp_thread()
    {
        // SAFETY: the title's input holds one block of the stream (1024 mono frames).
        let input = Box::new(unsafe { command.input.cast::<[f32; conv::BLOCK]>().read() });
        let status = &mut *stream.status;
        let next = status.submitted.wrapping_add(1);
        // SAFETY: the status block is read by title code on other threads.
        unsafe { std::ptr::write_volatile(&mut status.submitted, next) };
        stream.pending.fetch_add(1, Ordering::AcqRel);
        let job = Job {
            stream: stream as *mut Stream,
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
    if !command.output.is_null() {
        if let (Some(c), false) = (stream.conv.as_mut(), command.input.is_null()) {
            // SAFETY: the title's input and output buffers each hold one
            // block of the stream (1024 mono frames) and are apart.
            let (input, output) = unsafe {
                (
                    &*command.input.cast::<[f32; conv::BLOCK]>(),
                    std::slice::from_raw_parts_mut(command.output, conv::BLOCK),
                )
            };
            c.process(input, command.gains, output);
        } else {
            let samples = (stream.frames * stream.channels) as usize;
            // SAFETY: the title's output buffer holds one block of the stream.
            unsafe { std::ptr::write_bytes(command.output, 0, samples) };
        }
    }
    // The output is written before the status says the command completed.
    std::sync::atomic::fence(std::sync::atomic::Ordering::Release);
    let status = &mut *stream.status;
    let next = status.submitted.wrapping_add(1);
    // SAFETY: the status block is read by title code on other threads.
    unsafe {
        std::ptr::write_volatile(&mut status.submitted, next);
        std::ptr::write_volatile(&mut status.result, S_OK);
        std::ptr::write_volatile(&mut status.completed, next);
    }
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
            dsp: std::ptr::null_mut(),
            frames: conv::BLOCK as u32,
            channels: 1,
            status: Box::new(Status {
                submitted: 1,
                completed: 0,
                reserved: 0,
                result: E_INVALIDARG,
            }),
            conv: None,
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
        assert_eq!((stream.status.completed, stream.status.result), (1, S_OK));
        assert_eq!(stream.pending.load(Ordering::Acquire), 0);
    }
}
