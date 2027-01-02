//! The console's audio hardware (`AcpHal.dll`):
//!
//! * the APU heap: host memory with 32-bit device addresses;
//! * SHAPE context arrays allocated from it;
//! * the audio coprocessor's command and message queues, where every
//!   command completes at once and is acknowledged as the hardware would;
//! * the XMA decoder: enabled XMA contexts are decoded on a thread of ours
//!   into their output rings, like the hardware does.
//!
//! SHAPE's other units (rate conversion, EQ, filters, mixing through
//! flowgraphs) are not emulated, so voices that need them stay silent.
//! Mixed audio leaves through the host's WASAPI, which titles and
//! middleware reach through COM like on PC. fmod's console build sets up
//! the coprocessor inside `System_Create` and waits there for its first
//! command to be acknowledged; the title uses only XMA contexts.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::Layout;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard};
use std::time::Instant;

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

/// With this module's trace log (diagnostics builds): logs once a second
/// what a `Sleep(1)` takes in this process (the title's millisecond waits
/// get the same).
#[cfg(feature = "diagnostics")]
pub fn timing_probe() {
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("jaxe timing probe".into())
        .spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let at = Instant::now();
                // SAFETY: plain wait.
                unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
                let ms = at.elapsed().as_secs_f32() * 1000.0;
                tracing::trace!(ms, "Sleep(1): took");
            }
        });
}

const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// The APU heap.

struct Block {
    size: usize,
    apu: u32,
    layout: Layout,
}

struct Heap {
    /// By host address.
    blocks: BTreeMap<usize, Block>,
    /// Host address by device address.
    by_apu: BTreeMap<u32, usize>,
    /// Free device address ranges, start to end, merged with neighbours.
    free: BTreeMap<u32, u32>,
    /// Set by `ApuCreateHeap` or the first allocation: the heap exists.
    created: bool,
}

static HEAP: Mutex<Heap> = Mutex::new(Heap {
    blocks: BTreeMap::new(),
    by_apu: BTreeMap::new(),
    free: BTreeMap::new(),
    created: false,
});

/// Device addresses start above 0, which means "none" to titles.
const APU_BASE: u32 = 0x0001_0000;

impl Heap {
    /// First fit in the free ranges.
    fn take(&mut self, size: u32, align: u32) -> Option<u32> {
        if self.free.is_empty() && !self.created {
            self.free.insert(APU_BASE, u32::MAX);
        }
        self.created = true;
        let (start, end, apu) = self.free.iter().find_map(|(&start, &end)| {
            let apu = start.checked_next_multiple_of(align)?;
            (apu.checked_add(size)? <= end).then_some((start, end, apu))
        })?;
        self.free.remove(&start);
        if start < apu {
            self.free.insert(start, apu);
        }
        if apu + size < end {
            self.free.insert(apu + size, end);
        }
        Some(apu)
    }

    fn give_back(&mut self, mut start: u32, mut end: u32) {
        if let Some((&before, &before_end)) = self.free.range(..start).next_back()
            && before_end == start
        {
            self.free.remove(&before);
            start = before;
        }
        if let Some(after_end) = self.free.remove(&end) {
            end = after_end;
        }
        self.free.insert(start, end);
    }
}

/// Zeroed host memory and its device address.
fn heap_alloc(size: usize, align: usize) -> Option<(*mut u8, u32)> {
    let layout = Layout::from_size_align(size.max(1), align.max(16)).ok()?;
    let mut heap = lock(&HEAP);
    let apu = heap.take(u32::try_from(layout.size()).ok()?, align as u32)?;
    // SAFETY: non-zero size.
    let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
    if ptr.is_null() {
        heap.give_back(apu, apu + layout.size() as u32);
        return None;
    }
    heap.blocks
        .insert(ptr as usize, Block { size, apu, layout });
    heap.by_apu.insert(apu, ptr as usize);
    // The big ones are named in the log: they are the title's audio memory
    // given out of our allocator, which the memory line counts as ours.
    if size >= 32 << 20 {
        tracing::debug!(mb = size >> 20, at = ?ptr, "audio memory: given to the title from our allocator");
    }
    Some((ptr, apu))
}

fn heap_free(ptr: *mut u8) {
    let mut heap = lock(&HEAP);
    let Some(block) = heap.blocks.remove(&(ptr as usize)) else {
        return;
    };
    heap.by_apu.remove(&block.apu);
    heap.give_back(block.apu, block.apu + block.layout.size() as u32);
    drop(heap);
    // SAFETY: allocated by `heap_alloc` with this layout.
    unsafe { std::alloc::dealloc(ptr, block.layout) };
}

/// Sizes the heap once, before anything is allocated from it. The console
/// reserves both parts up front; we allocate per block, so the sizes only
/// decide whether the call is valid.
// shortcut: the cached and non-cached sizes are not enforced as limits;
// enforce them if a title relies on running out.
pub extern "system" fn ApuCreateHeap(cached: u32, _non_cached: u32) -> HRESULT {
    const ALREADY_ALLOCATED: HRESULT = 0x8ACA_0001_u32 as i32;
    if cached == 0 {
        return E_INVALIDARG;
    }
    let mut heap = lock(&HEAP);
    if heap.created {
        return ALREADY_ALLOCATED;
    }
    heap.created = true;
    heap.free.insert(APU_BASE, u32::MAX);
    S_OK
}

/// The host address of a device address, null outside the heap.
pub extern "system" fn ApuMapApuAddress(apu: u32) -> *mut c_void {
    heap_unmap(apu).map_or(std::ptr::null_mut(), |p| p.cast())
}

/// The device address of any byte of a heap block, 0 elsewhere.
fn heap_map(ptr: usize) -> u32 {
    let heap = lock(&HEAP);
    match heap.blocks.range(..=ptr).next_back() {
        Some((&start, block)) if ptr < start + block.size.max(1) => {
            block.apu + (ptr - start) as u32
        }
        _ => 0,
    }
}

/// The host address of a device address, if a heap block holds it.
fn heap_unmap(apu: u32) -> Option<*mut u8> {
    let heap = lock(&HEAP);
    let (&start, &host) = heap.by_apu.range(..=apu).next_back()?;
    let block = &heap.blocks[&host];
    (apu < start.saturating_add(block.size.max(1) as u32))
        .then(|| (host + (apu - start) as usize) as *mut u8)
}

/// `len` bytes of title memory at a device address, if one heap block holds
/// them all.
fn heap_bytes<'a>(apu: u32, len: usize) -> Option<&'a mut [u8]> {
    let heap = lock(&HEAP);
    let (&start, &host) = heap.by_apu.range(..=apu).next_back()?;
    let offset = (apu - start) as usize;
    (offset + len <= heap.blocks[&host].size)
        // SAFETY: inside a live heap block, which the title and the audio
        // hardware share like on the console.
        .then(|| unsafe { std::slice::from_raw_parts_mut((host + offset) as *mut u8, len) })
}

pub extern "system" fn ApuAlloc(
    out: *mut *mut c_void,
    apu: *mut u32,
    size: u32,
    align: u32,
    _flags: u32,
) -> HRESULT {
    if out.is_null() || size == 0 || align < 4 || !align.is_power_of_two() {
        return E_INVALIDARG;
    }
    let Some((ptr, address)) = heap_alloc(size as usize, align as usize) else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: checked non-null; optional out parameter checked below.
    unsafe {
        out.write(ptr.cast());
        if !apu.is_null() {
            apu.write(address);
        }
    }
    S_OK
}

pub extern "system" fn ApuFree(ptr: *mut c_void) {
    heap_free(ptr.cast());
}

pub extern "system" fn ApuMapVirtualAddress(ptr: *const c_void) -> u32 {
    heap_map(ptr as usize)
}

pub extern "system" fn ApuIsVirtualAddressValid(ptr: *const c_void, align: u32) -> bool {
    let apu = heap_map(ptr as usize);
    apu != 0 && (align == 0 || apu.is_multiple_of(align))
}

// SHAPE context arrays.

/// Six counts (rate conversion, EQ/compression, filter/volume, DMA, XMA,
/// PCM), then the six arrays and their device addresses.
#[repr(C, packed)]
pub struct ShapeContexts {
    counts: [u32; 6],
    arrays: [*mut c_void; 6],
    apu: [u32; 6],
}

/// Bytes per context: rate conversion, DMA and XMA as fmod clears them;
/// the others (not seen yet) get a generous upper bound.
const CONTEXT_BYTES: [usize; 6] = [32, 256, 256, 16, 64, 256];

static CONTEXTS: Mutex<Option<[usize; 6]>> = Mutex::new(None);

pub extern "system" fn AcpHalAllocateShapeContexts(contexts: *mut ShapeContexts) -> HRESULT {
    if contexts.is_null() {
        return E_INVALIDARG;
    }
    let mut allocated = lock(&CONTEXTS);
    if allocated.is_some() {
        return E_FAIL;
    }
    // SAFETY: the title passes its request; packed fields are copied out.
    let counts = unsafe { std::ptr::addr_of!((*contexts).counts).read_unaligned() };
    let mut arrays: [*mut c_void; 6] = [std::ptr::null_mut(); 6];
    let mut addresses = [0u32; 6];
    for i in 0..6 {
        if counts[i] == 0 {
            continue;
        }
        let Some((ptr, apu)) = heap_alloc(counts[i] as usize * CONTEXT_BYTES[i], 256) else {
            arrays.iter().for_each(|&p| heap_free(p.cast()));
            return E_OUTOFMEMORY;
        };
        (arrays[i], addresses[i]) = (ptr.cast(), apu);
    }
    // SAFETY: as above.
    unsafe {
        std::ptr::addr_of_mut!((*contexts).arrays).write_unaligned(arrays);
        std::ptr::addr_of_mut!((*contexts).apu).write_unaligned(addresses);
    }
    *allocated = Some(arrays.map(|p| p as usize));
    let mut xma = XMA.write().unwrap_or_else(|e| e.into_inner());
    xma.array = arrays[4] as usize;
    xma.active = ActiveVoices::new(counts[4] as usize);
    xma.slots = (0..counts[4])
        .map(|_| Slot {
            voice: Mutex::new(None),
            ring: Mutex::new(Taken::default()),
        })
        .collect();
    S_OK
}

pub extern "system" fn AcpHalReleaseShapeContexts() -> HRESULT {
    match lock(&CONTEXTS).take() {
        Some(arrays) => {
            *XMA.write().unwrap_or_else(|e| e.into_inner()) = Xma::EMPTY;
            arrays.iter().for_each(|&p| heap_free(p as *mut u8));
            S_OK
        }
        None => E_FAIL,
    }
}

// The XMA decoder.
//
// An XMA context (16 words in the shared context array) names up to two
// input buffers of 2 KiB packets, a ring of 256-byte output blocks the
// hardware fills with 16-bit PCM, and the read offset the title advances
// by command. Words and bit fields, as titles write them:
// 0: input 0 size in packets (0-11), loop count (12-19, 255 forever),
//    valid inputs (20-21), output size in blocks (22-26), write block
//    (27-31, hardware);
// 1: input 1 size (0-11), loop end subframe (12-13), loop start subframes
//    to skip (17-19), subframes to skip at the start (24-26), sample rate
//    (27-28: 24, 32, 44.1, 48 kHz), stereo (29), output writable (31);
// 2: read position in bits (0-25), error status (26-30), error (31);
// 3: loop start in bits (0-25); 4: loop end in bits (0-25), current input
//    (31); 5, 6: input addresses; 7: output address; 8: overlap buffer;
//    9: read block (0-4).
// Titles read back only the write block, "writable" and the read block,
// and take whatever lies between read and write.
// shortcut: each enabled context decodes from a cold state and the overlap
// buffer is ignored (titles copy it between consecutive contexts of one
// voice); keep decoder state there if a title's seams turn out audible.
//
// Locks. The title sends its commands from its time-critical mixer thread,
// and on the console none of them waits for the decoder, which is
// hardware. Here the decoder is a thread of ordinary priority, and a lock
// it holds while it is preempted holds the mixer for as long (a waiter's
// priority is not passed on to the holder). So a context has two locks,
// each held over no more than it guards:
// - `ring`, over the ring's words that both sides write: the read block
//   and "writable" (set) by the read command, the write block and
//   "writable" (cleared) by the decoder. The decoder takes it once a
//   block, when the block's samples are in place, for those words alone.
//   A read command takes no other lock, so it never waits for decoding.
// - `voice`, over the decoding state. The decoder holds it for one output
//   block and then goes on to the next context (`Xma::pump`), so enabling
//   or disabling a context waits for one block's decoding at most, and
//   when many rings are empty at once (after a load) every voice has its
//   first block before any has its second.
// Where both are held, `voice` is taken first.

use jaxe_formats::xma;

const ENABLE_XMA: u32 = 5;
const ENABLE_XMAS: u32 = 6;
const DISABLE_XMA: u32 = 7;
const DISABLE_XMAS: u32 = 8;
const ADVANCE_XMA_READ: u32 = 18;

const BLOCK_BYTES: usize = 256;
const SAMPLES_PER_BLOCK: usize = BLOCK_BYTES / 2;
/// Error status: the input ran out.
const INPUT_INVALID: u32 = 4;

struct Voice {
    decoder: Option<xma::Decoder>,
    pcm: VecDeque<i16>,
    /// Samples per channel still to drop (start or loop subframe skips).
    skip: usize,
    ended: bool,
    trace: Trace,
}

/// What a voice did, for the debug log when it is disabled.
struct Trace {
    since: Instant,
    /// Samples per channel written to the ring.
    produced: usize,
    frames: u32,
    bad_frames: u32,
    /// The loudest sample written.
    peak: i16,
    /// Milliseconds after enabling when the input ran out.
    ended_ms: Option<u128>,
    /// TEMPORARY (phone audio): the stall line was written for this voice.
    stall_said: bool,
}

/// What the title took from a context's ring since it was enabled, for
/// the debug log: blocks (command 18), how often, and how often less than
/// the whole ring.
#[derive(Clone, Copy, Default)]
struct Taken {
    blocks: usize,
    takes: u32,
    partial_takes: u32,
}

/// A context's state on our side, under its two locks (the text above).
struct Slot {
    /// `Some` while the context is enabled.
    voice: Mutex<Option<Voice>>,
    /// Held over every write of the ring's shared words.
    ring: Mutex<Taken>,
}

struct Xma {
    /// Host address of the context array.
    array: usize,
    /// One entry per context.
    slots: Vec<Slot>,
    active: ActiveVoices,
}

/// Which contexts hold a voice, so `pump` skips the rest. Changed under the slot's voice lock;
/// only a hint: the decoder still checks the voice under its lock.
struct ActiveVoices(Vec<AtomicU64>);

impl ActiveVoices {
    fn new(count: usize) -> Self {
        Self((0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }

    fn set(&self, index: u32, enabled: bool) {
        let Some(word) = self.0.get(index as usize / 64) else {
            return;
        };
        let bit = 1u64 << (index % 64);
        if enabled {
            word.fetch_or(bit, Ordering::Release);
        } else {
            word.fetch_and(!bit, Ordering::Release);
        }
    }

    fn snapshot(&self, busy: &mut Vec<u32>) {
        busy.clear();
        for (i, word) in self.0.iter().enumerate() {
            let mut bits = word.load(Ordering::Acquire);
            while bits != 0 {
                busy.push(i as u32 * 64 + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn sparse_voice_snapshot_matches_sequential_updates() {
        let mut busy = vec![900];
        ActiveVoices::new(0).snapshot(&mut busy);
        assert!(busy.is_empty());
        let set = ActiveVoices::new(257);
        let mut enabled = [false; 257];
        for i in 0..4096 {
            let index = i * 41 % enabled.len();
            enabled[index] = (i / 29) % 2 == 0;
            set.set(index as u32, enabled[index]);
            set.snapshot(&mut busy);
            assert!(busy.iter().copied().eq((0..257).filter(|&j| enabled[j as usize])));
        }
    }

    #[test]
    fn updates_do_not_lose_neighbors_in_the_same_word() {
        let set = ActiveVoices::new(65);
        std::thread::scope(|s| {
            for worker in 0..8 {
                let set = &set;
                s.spawn(move || {
                    for i in (worker..65).step_by(8) {
                        set.set(i, true);
                        set.set(i, false);
                        set.set(i, true);
                    }
                });
            }
        });
        let mut busy = Vec::new();
        set.snapshot(&mut busy);
        assert!(busy.into_iter().eq(0..65));
    }
}

impl Xma {
    const EMPTY: Xma = Xma {
        array: 0,
        slots: Vec::new(),
        active: ActiveVoices(Vec::new()),
    };
}

/// `m`'s guard for a command of the title's; a diagnostics build keeps the
/// longest wait for one (the report's line).
fn lock_for_command<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    #[cfg(feature = "diagnostics")]
    let at = Instant::now();
    let guard = lock(m);
    #[cfg(feature = "diagnostics")]
    count::WAIT_US.fetch_max(at.elapsed().as_micros() as u64, Ordering::Relaxed);
    guard
}

/// Counts for the diagnostics report's line.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    pub(super) static ENABLES: AtomicU64 = AtomicU64::new(0);
    pub(super) static DISABLES: AtomicU64 = AtomicU64::new(0);
    pub(super) static READS: AtomicU64 = AtomicU64::new(0);
    /// Read commands that left a ring empty while its context had input.
    pub(super) static DRAINED: AtomicU64 = AtomicU64::new(0);
    /// The longest wait of a command for a context's lock.
    pub(super) static WAIT_US: AtomicU64 = AtomicU64::new(0);
    /// The decoder's longest pass, and its longest rest between two passes
    /// after one that found contexts enabled.
    pub(super) static PASS_US: AtomicU64 = AtomicU64::new(0);
    pub(super) static REST_US: AtomicU64 = AtomicU64::new(0);
    /// Contexts enabled at the decoder's last pass.
    pub(super) static ACTIVE: AtomicU64 = AtomicU64::new(0);

    /// The report's line (`jaxe_gpu::on_report`); none while no context is
    /// enabled and no command came.
    pub(super) fn report() {
        let [enables, disables, reads, drained, wait, pass, rest] = [
            &ENABLES, &DISABLES, &READS, &DRAINED, &WAIT_US, &PASS_US, &REST_US,
        ]
        .map(|n| n.swap(0, Relaxed));
        let active = ACTIVE.load(Relaxed);
        if active + enables + disables + reads == 0 {
            return;
        }
        tracing::debug!(
            "XMA since the last line: {active} contexts enabled at the decoder's last pass; the title's commands: \
             {enables} enables, {disables} disables, {reads} reads, the longest wait of one for a context's lock \
             {wait} us; {drained} reads left a ring empty whose context had input (the title took all that was \
             decoded); the decoder's longest pass {pass} us, its longest rest between passes with contexts enabled \
             {rest} us (2000 asked)"
        );
    }
}

/// Written only when the context arrays are allocated or released.
static XMA: RwLock<Xma> = RwLock::new(Xma::EMPTY);

fn xma() -> RwLockReadGuard<'static, Xma> {
    XMA.read().unwrap_or_else(|e| e.into_inner())
}

/// A context's words in title memory.
#[derive(Clone, Copy)]
struct Context(*mut u32);

impl Context {
    /// A word, which the title reads and writes meanwhile, like the
    /// hardware's: the slot's locks order our own threads only.
    fn word(&self, word: usize) -> &AtomicU32 {
        // SAFETY: inside the context array, which outlives its contexts and
        // is aligned to 256 bytes; only accessed atomically here.
        unsafe { AtomicU32::from_ptr(self.0.add(word)) }
    }

    fn get(self, word: usize) -> u32 {
        // Pairs with the title's store of the word, behind the input it names.
        self.word(word).load(Ordering::Acquire)
    }

    fn field(self, word: usize, shift: u32, bits: u32) -> u32 {
        (self.get(word) >> shift) & ((1 << bits) - 1)
    }

    /// Changes this field's bits and no others, in one step: the title marks
    /// the input it has just filled in the same word (0) in which the decoder
    /// moves its write block and takes the other input's mark away. Read and
    /// written back in two steps, a mark set in between was lost and that
    /// input never played.
    fn set_field(self, word: usize, shift: u32, bits: u32, value: u32) {
        let mask = ((1u32 << bits) - 1) << shift;
        // Release: the samples are in before the title sees the write block.
        let _ = self
            .word(word)
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |now| {
                Some((now & !mask) | ((value << shift) & mask))
            });
    }

    /// Gives the used-up input `current` back to the title, which may fill it again at once,
    /// long before the next frame is decoded. So the decoder moves on first: an input that
    /// waits is read before the one filled after it.
    fn hand_back(self, current: u32) {
        let other = 1 - current;
        let (used, waiting) = (1 << (20 + current), 1 << (20 + other));
        self.set_field(2, 0, 26, 0);
        // In one step, as the title may fill the other input meanwhile.
        let alone = self
            .word(0)
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |now| {
                (now & waiting == 0).then_some(now & !used)
            });
        if alone.is_err() {
            self.set_field(4, 31, 1, other);
            self.set_field(0, 20 + current, 1, 0);
        }
    }

    fn channels(self) -> usize {
        1 + self.field(1, 29, 1) as usize
    }
}

impl Xma {
    fn context(&self, index: u32) -> Option<Context> {
        ((index as usize) < self.slots.len() && self.array != 0)
            .then(|| Context((self.array + index as usize * 64) as *mut u32))
    }

    fn enable(&self, index: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let slot = &self.slots[index as usize];
        let mut voice = lock_for_command(&slot.voice);
        context.set_field(2, 26, 6, 0);
        tracing::trace!(
            index,
            words = ?(0..10).map(|w| format!("{:08x}", context.get(w))).collect::<Vec<_>>(),
            "XMA voice: enabled"
        );
        *voice = Some(Voice {
            decoder: None,
            pcm: VecDeque::new(),
            skip: context.field(1, 24, 3) as usize * xma::SUBFRAME_SAMPLES,
            ended: false,
            trace: Trace {
                since: Instant::now(),
                produced: 0,
                frames: 0,
                bad_frames: 0,
                peak: 0,
                ended_ms: None,
                stall_said: false,
            },
        });
        *lock(&slot.ring) = Taken::default();
        self.active.set(index, true);
        drop(voice);
        #[cfg(feature = "diagnostics")]
        count::ENABLES.fetch_add(1, Ordering::Relaxed);
        wake_decoder(index);
    }

    fn disable(&self, index: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let slot = &self.slots[index as usize];
        let (voice, taken) = {
            let mut voice = lock_for_command(&slot.voice);
            self.active.set(index, false);
            (voice.take(), *lock(&slot.ring))
        };
        #[cfg(feature = "diagnostics")]
        count::DISABLES.fetch_add(1, Ordering::Relaxed);
        let Some(voice) = voice else {
            return;
        };
        let t = &voice.trace;
        // TEMPORARY (phone audio): a voice that decoded bad frames or wrote nothing but zeros.
        {
            static SAID: AtomicU32 = AtomicU32::new(0);
            if (t.bad_frames > 0 || t.peak == 0) && SAID.fetch_add(1, Ordering::Relaxed) < 200 {
                tracing::debug!(
                    index,
                    ms = t.since.elapsed().as_millis(),
                    produced = t.produced,
                    frames = t.frames,
                    bad_frames = t.bad_frames,
                    peak = t.peak,
                    input_ended_ms = ?t.ended_ms,
                    "XMA voice: disabled with bad frames or no sound"
                );
            }
        }
        tracing::trace!(
            index,
            ms = t.since.elapsed().as_millis(),
            produced = t.produced,
            taken = taken.blocks * SAMPLES_PER_BLOCK / context.channels(),
            takes = taken.takes,
            partial_takes = taken.partial_takes,
            frames = t.frames,
            bad_frames = t.bad_frames,
            peak = t.peak,
            input_ended_ms = ?t.ended_ms,
            read_bit = context.field(2, 0, 26),
            input_bits = context.field(0, 0, 12) * xma::PACKET_BYTES as u32 * 8,
            "XMA voice: disabled"
        );
    }

    /// Moves the title's read block on, which frees output space.
    fn advance_read(&self, index: u32, blocks: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        // The decoder writes "writable" too, and its write block against
        // this read block.
        let mut taken = lock_for_command(&self.slots[index as usize].ring);
        let size = context.field(0, 22, 5).max(1);
        // The count is the title's: reduced first, so the sum stays small.
        let read = (context.field(9, 0, 5) + blocks % size) % size;
        context.set_field(9, 0, 5, read);
        if blocks > 0 {
            context.set_field(1, 31, 1, 1);
        }
        taken.blocks += blocks as usize;
        taken.takes += 1;
        taken.partial_takes += u32::from(blocks < size);
        #[cfg(feature = "diagnostics")]
        {
            count::READS.fetch_add(1, Ordering::Relaxed);
            // Empty (writable, and the write block at the read block) before the input ran out.
            if context.field(1, 31, 1) == 1
                && context.field(0, 27, 5) == read
                && context.field(2, 31, 1) == 0
            {
                count::DRAINED.fetch_add(1, Ordering::Relaxed);
            }
        }
        drop(taken);
        wake_decoder(index);
    }

    /// Fills the output of every enabled context of decoder `worker` of
    /// `workers` (the contexts whose index is `worker` modulo `workers`) as
    /// far as it has room, going round them a block at a time (the locks'
    /// text above). `busy` is the caller's list, kept between calls for its
    /// memory. Returns enabled contexts, shortest ring and pass time in microseconds.
    fn pump(&self, busy: &mut Vec<u32>, worker: u32, workers: u32) -> (u32, u64, u64) {
        let start = Instant::now();
        self.active.snapshot(busy);
        busy.retain(|i| i % workers == worker);
        let mut active = 0;
        // The shortest ring among them, in microseconds of sound: a pass longer than it can
        // let that ring run dry.
        let mut shortest_us = u64::MAX;
        let mut first = true;
        // Each round keeps the contexts it wrote a block for.
        while !busy.is_empty() {
            busy.retain(|&index| {
                let Some(context) = self.context(index) else {
                    return false;
                };
                let slot = &self.slots[index as usize];
                let mut voice = lock(&slot.voice);
                let Some(voice) = &mut *voice else {
                    return false;
                };
                if first {
                    active += 1;
                    let ring = ring_us(context);
                    if ring != 0 {
                        shortest_us = shortest_us.min(ring);
                    }
                }
                step(index, context, voice, &slot.ring)
            });
            first = false;
        }
        let took = start.elapsed();
        if took.as_millis() >= 4 {
            tracing::debug!(
                worker,
                active,
                ms = took.as_millis(),
                shortest_ring_ms = shortest_us as f64 / 1000.0,
                "XMA decoding: a slow pass"
            );
        }
        #[cfg(feature = "diagnostics")]
        {
            count::PASS_US.fetch_max(took.as_micros() as u64, Ordering::Relaxed);
            count::ACTIVE.store(u64::from(active), Ordering::Relaxed);
        }
        (active, shortest_us, took.as_micros() as u64)
    }
}

/// How long a context's whole output ring plays, in microseconds.
fn ring_us(context: Context) -> u64 {
    const RATES: [u64; 4] = [24_000, 32_000, 44_100, 48_000];
    let blocks = u64::from(context.field(0, 22, 5));
    let frames = blocks * SAMPLES_PER_BLOCK as u64 / context.channels() as u64;
    frames * 1_000_000 / RATES[context.field(1, 27, 2) as usize]
}

/// Decodes and writes one output block of an enabled context whose ring
/// has room; false when it wrote none (the ring full, the input used up,
/// or nothing decoded this time).
fn step(index: u32, context: Context, voice: &mut Voice, ring: &Mutex<Taken>) -> bool {
    let size = context.field(0, 22, 5);
    if size == 0 {
        return false;
    }
    // TEMPORARY (phone audio): the title disables a context once it has taken the samples it
    // expects (`aud_xma_voice_update`); one whose input is used up and that stays enabled was
    // given fewer than that, and its voice never finishes.
    let t = &mut voice.trace;
    if voice.ended
        && voice.pcm.is_empty()
        && !t.stall_said
        && t.ended_ms
            .is_some_and(|ended| t.since.elapsed().as_millis() > ended + 1000)
    {
        t.stall_said = true;
        tracing::debug!(
            index,
            produced = t.produced,
            taken = lock(ring).blocks * SAMPLES_PER_BLOCK / context.channels(),
            frames = t.frames,
            bad_frames = t.bad_frames,
            input_ended_ms = ?t.ended_ms,
            read_bit = context.field(2, 0, 26),
            input_bits = context.field(0, 0, 12) * xma::PACKET_BYTES as u32 * 8,
            "XMA voice: input used up and still enabled 1 s later (expected 0)"
        );
    }
    // Full. Only the decoder clears "writable", so room seen here without the ring's lock is
    // still there when the block is written.
    if context.field(1, 31, 1) == 0 {
        return false;
    }
    // One decode step can leave less than a block (a switch of input buffer, a start skip
    // of whole subframes), so it is repeated until a block is there or the stream ends; a
    // tail shorter than a block still goes out. Sixteen steps without a sample give up.
    let mut empty_steps = 0u32;
    while voice.pcm.len() < SAMPLES_PER_BLOCK {
        let before = voice.pcm.len();
        if !decode(context, voice) {
            if voice.pcm.is_empty() {
                return false;
            }
            break;
        }
        if voice.pcm.len() == before {
            empty_steps += 1;
            if empty_steps > 16 {
                return false;
            }
        } else {
            empty_steps = 0;
        }
    }
    // The write block is the decoder's alone to move, and the title takes nothing past it:
    // the samples go in before the ring's lock.
    let write = context.field(0, 27, 5);
    let address = context.get(7) as usize + write as usize * BLOCK_BYTES;
    let Some(out) = heap_bytes(address as u32, BLOCK_BYTES) else {
        return false;
    };
    voice.trace.peak = write_pcm_block(&mut voice.pcm, voice.trace.peak, out);
    voice.trace.produced += SAMPLES_PER_BLOCK / context.channels();
    let write = (write + 1) % size;
    let _ring = lock(ring);
    context.set_field(0, 27, 5, write);
    if write == context.field(9, 0, 5) {
        // Full: nothing more until the title advances its read block.
        context.set_field(1, 31, 1, 0);
    }
    true
}

/// Write a block before publishing the new ring index. The two slices
/// cover wrapped PCM without moving the queue or popping per sample.
/// As in vodka 7c6c5d18, consume only samples that reached the destination.
fn write_pcm_block(pcm: &mut VecDeque<i16>, mut peak: i16, out: &mut [u8]) -> i16 {
    debug_assert_eq!(out.len(), BLOCK_BYTES);
    let used = pcm.len().min(SAMPLES_PER_BLOCK);
    let (a, b) = pcm.as_slices();
    let first = used.min(a.len());
    let (x, y) = out[..used * 2].split_at_mut(first * 2);
    for (dst, src) in [(x, &a[..first]), (y, &b[..used - first])] {
        for (pair, &sample) in dst.as_chunks_mut::<2>().0.iter_mut().zip(src) {
            pair.copy_from_slice(&sample.to_le_bytes());
            peak = peak.max(sample.saturating_abs());
        }
    }
    out[used * 2..].fill(0);
    pcm.drain(..used);
    peak
}

/// Decodes the next frame of the current input into `voice.pcm`; false
/// when there is nothing left to decode.
fn decode(context: Context, voice: &mut Voice) -> bool {
    if voice.ended {
        return false;
    }
    let channels = context.channels();
    let mut current = context.field(4, 31, 1);
    let valid = context.field(0, 20, 2);
    if valid & (1 << current) == 0 {
        if valid & (1 << (1 - current)) == 0 {
            // Out of input: the overlap tail, then nothing.
            if let Some(decoder) = &mut voice.decoder {
                let mut tail = Vec::new();
                decoder.flush(&mut tail);
                voice.pcm.extend(tail);
            }
            voice.ended = true;
            voice.trace.ended_ms = Some(voice.trace.since.elapsed().as_millis());
            context.set_field(2, 26, 5, INPUT_INVALID);
            context.set_field(2, 31, 1, 1);
            return !voice.pcm.is_empty();
        }
        current = 1 - current;
        context.set_field(4, 31, 1, current);
        context.set_field(2, 0, 26, 0);
    }
    let (address, packets) = match current {
        0 => (context.get(5), context.field(0, 0, 12)),
        _ => (context.get(6), context.field(1, 0, 12)),
    };
    let Some(data) = heap_bytes(address & !0x7ff, packets as usize * xma::PACKET_BYTES) else {
        context.hand_back(current);
        return true;
    };
    let mut at = context.field(2, 0, 26) as usize;
    if at < 32 {
        at = 32 + xma::packet(data, 0).map_or(0, |p| p.first_frame_bit as usize);
    }
    let Some(frame) = xma::read_frame(data, at) else {
        // This input is used up.
        context.hand_back(current);
        return true;
    };
    let decoder = voice.decoder.get_or_insert_with(|| {
        const RATES: [u32; 4] = [24_000, 32_000, 44_100, 48_000];
        xma::Decoder::new(channels, RATES[context.field(1, 27, 2) as usize])
    });
    let mut pcm = Vec::with_capacity(xma::FRAME_SAMPLES * channels);
    voice.trace.frames += 1;
    if let Err(e) = decoder.decode(&frame.data, frame.bits, &mut pcm) {
        voice.trace.bad_frames += 1;
        if voice.trace.bad_frames <= 2 {
            tracing::debug!(
                at,
                bits = frame.bits,
                head = ?&frame.data[..frame.data.len().min(8)],
                %e,
                "XMA frame: did not decode"
            );
        }
    }
    let mut next = frame.next.unwrap_or(0);
    let loops = context.field(0, 12, 8);
    let loop_end = context.field(4, 0, 26) as usize;
    let ends_loop = loop_end != 0
        && (frame.start == loop_end
            || (frame.start < loop_end && frame.next.is_none_or(|n| loop_end < n)));
    // The loop start's skip belongs to the next frame: this frame's own skip is used first.
    let mut next_skip = None;
    if loops > 0 && ends_loop {
        let keep = (context.field(1, 12, 2) as usize + 1) * xma::SUBFRAME_SAMPLES * channels;
        pcm.truncate(keep);
        next = context.field(3, 0, 26) as usize;
        next_skip = Some(context.field(1, 17, 3) as usize * xma::SUBFRAME_SAMPLES);
        if loops != 255 {
            context.set_field(0, 12, 8, loops - 1);
        }
    }
    let skip = (voice.skip * channels).min(pcm.len());
    voice.skip -= skip / channels;
    voice.pcm.extend(&pcm[skip..]);
    if let Some(skip) = next_skip {
        voice.skip = skip;
    }
    if next == 0 {
        context.hand_back(current);
    } else {
        context.set_field(2, 0, 26, next as u32);
    }
    true
}

/// Starts the decoding thread on the first enabled voice, and has it fill
/// rings now: a voice just enabled or read from.
/// Whether the sound threads go into Windows' class for sound threads
/// (`JAXE_SOUND_THREADS=0`: no, every thread at the priority it had).
///
/// On the console the sound hardware and a core of its own keep the mixer on
/// time. Here the title's mixer, what paces it and our XMA decoder are a few
/// threads among dozens on cores that are all busy, and the title sets a dozen
/// of its own threads to the highest of the ordinary priorities. A mixer that
/// waits its turn for a core hands Windows its sound late, and the output stops
/// and starts every few milliseconds: a fast, rough stutter.
pub(crate) fn sound_threads() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_SOUND_THREADS").map_or(true, |v| v.trim() != "0"))
}

/// Puts the calling thread in Windows' class for sound threads ("Pro
/// Audio", which runs above every thread of a game); false if Windows
/// refused.
pub(crate) fn sound_class() -> bool {
    sound_class_task().is_some()
}

/// [`sound_class`], with Windows' handle for the calling thread's task in
/// the class (as a number), to take it out again
/// ([`leave_sound_class`]); `None` if Windows refused.
pub(crate) fn sound_class_task() -> Option<usize> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let name: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        let mut index = 0u32;
        // SAFETY: a null-terminated name and an output for the task index.
        let task = unsafe { AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut index) };
        (!task.is_null()).then_some(task as usize)
    }
    #[cfg(not(windows))]
    None
}

/// Takes the calling thread out of the sound class: `task` from
/// [`sound_class_task`] on this same thread.
pub(crate) fn leave_sound_class(task: usize) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::AvRevertMmThreadCharacteristics;
        // SAFETY: the calling thread's own task handle.
        unsafe { AvRevertMmThreadCharacteristics(task as windows_sys::Win32::Foundation::HANDLE) };
    }
    #[cfg(not(windows))]
    let _ = task;
}

/// A sound switch: `JAXE_<name>`, or the bare `<name>` (`APU_WORKERS`,
/// `DSP_THREAD`) as they are passed around spelled that way.
pub(crate) fn sound_switch(name: &str) -> Option<String> {
    std::env::var(format!("JAXE_{name}"))
        .or_else(|_| std::env::var(name))
        .ok()
}

/// Only apply the audio trials to a known small process topology. This
/// runs once when a worker pool starts. Existing switch aliases win.
pub(super) fn trial_worker(feature: &str, configured: Option<String>) -> Option<String> {
    if configured.is_some() || !jaxe_core::support::requested(feature) {
        return configured;
    }
    let threads = jaxe_gpu::work::visible_processors();
    let cores = super::placement::fast_core_count();
    let eligible = small_audio_pool(threads, cores);
    tracing::info!(feature, ?threads, ?cores, eligible, "support pack audio");
    eligible.then(|| "1".into())
}

fn small_audio_pool(threads: Option<usize>, cores: Option<usize>) -> bool {
    matches!((threads, cores), (Some(t @ 2..=8), Some(c @ 2..=4)) if c <= t)
}

#[test]
fn support_audio_excludes_large_or_unknown_topologies() {
    assert!(small_audio_pool(Some(8), Some(4)));
    assert!(small_audio_pool(Some(4), Some(4)));
    assert!(!small_audio_pool(Some(8), Some(8)));
    assert!(!small_audio_pool(Some(24), Some(4)));
    assert!(!small_audio_pool(Some(4), None));
    assert!(!small_audio_pool(None, Some(4)));
    assert_eq!(trial_worker("apu", Some("0".into())).as_deref(), Some("0"));
}

/// Sets up the calling thread, one of our own that does sound work apart
/// from the title (`what` it does): the console's float mode, and Windows'
/// class for sound threads at time critical priority ([`sound_threads`]).
pub(crate) fn sound_worker(what: &'static str) {
    super::placement::console_float_mode();
    let (mut class, mut set) = (false, false);
    #[cfg(windows)]
    if sound_threads() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
        };
        class = sound_class();
        // SAFETY: this thread's own priority.
        set = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } != 0;
    }
    tracing::info!(what, class, set, "sound thread of ours: sound class, time critical");
}

thread_local! {
    static SOUND_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The calling thread of the title works on its sound: it takes decoded
/// sound out of the rings (its mixer) or queues packets for the audio
/// decoder. From now on it runs in Windows' class for sound threads.
pub(crate) fn sound_thread_seen() {
    if SOUND_THREAD.replace(true) || !sound_threads() {
        return;
    }
    let class = sound_class();
    #[cfg(windows)]
    // SAFETY: the current thread's id.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    let thread = 0u32;
    tracing::info!(
        thread,
        class,
        "a thread of the title works on its sound: in Windows' class for sound threads"
    );
}

/// Starts the decoding thread on the first enabled voice, and has it fill
/// rings now: a voice just enabled or read from. The thread runs at
/// `JAXE_XMA_PRIORITY=<-2..2>` (not given: above normal). The GPU's helper
/// and submission threads run above normal too, and on a CPU of 8 cores their
/// ten-odd threads starved the decoder: a voice's output ring ran dry under a
/// submission's load and the audio lagged and stutters. At the helpers' level
/// it takes its turn again; a user of many cores who rather keeps the decoder
/// out of the way of everything sets 0. If the thread does not start, the log
/// says so and there is nothing to wake.
///
/// `JAXE_XMA_THREADS=<1..8>` (not given: 1) splits the contexts between that
/// many decoder threads, context `i` on thread `i` modulo their count, each
/// set up as above; `index` is the context whose decoder is woken. With one
/// thread every context waits for all the others' blocks: 40 to 160 voices
/// took 4 to 11 ms a pass on an i5-12600K, past the 2.7 ms of one block.
fn wake_decoder(index: u32) {
    static DECODERS: OnceLock<Vec<std::thread::Thread>> = OnceLock::new();
    let decoders = DECODERS.get_or_init(|| {
        let asked = std::env::var("JAXE_XMA_PRIORITY")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok());
        let priority = asked.map_or(1, |p| p.clamp(-2, 2));
        // Not asked for: Windows' class for sound threads (`sound_threads`).
        let classed = asked.is_none() && sound_threads();
        let workers = xma_threads();
        tracing::info!(
            priority,
            classed,
            threads = workers,
            "XMA decoder: thread (JAXE_XMA_PRIORITY, JAXE_XMA_THREADS)"
        );
        (0..workers)
            .map(|worker| spawn_decoder(worker, workers, priority, classed))
            .collect()
    });
    decoders[index as usize % decoders.len()].unpark();
}

/// The decoder threads `JAXE_XMA_THREADS` asks for: 1 to 8, 1 when unset or
/// not a number.
fn xma_threads() -> u32 {
    parse_xma_threads(std::env::var("JAXE_XMA_THREADS").ok().as_deref())
}

fn parse_xma_threads(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&n| n >= 1)
        .map_or(1, |n| n.min(8))
}

/// Starts decoder thread `worker` of `workers` ([`wake_decoder`]); the
/// calling thread's handle if it does not start (unparking it is harmless).
// Allow two passes per ring where possible. Work already done consumes
// that interval. Always park briefly even when the decoder falls behind.
fn refill_delay_us(shortest_us: u64, pass_us: u64) -> u64 {
    if shortest_us == u64::MAX {
        return 2_000;
    }
    (shortest_us / 2).saturating_sub(pass_us).clamp(250, 2_000)
}

#[test]
fn short_audio_rings_get_an_earlier_bounded_retry_after_a_slow_pass() {
    assert_eq!(refill_delay_us(2_666, 500), 833);
    assert_eq!(refill_delay_us(1_333, 4_000), 250);
    assert_eq!(refill_delay_us(20_000, 1_000), 2_000);
    assert_eq!(refill_delay_us(u64::MAX, 4_000), 2_000);
}

fn spawn_decoder(worker: u32, workers: u32, priority: i32, classed: bool) -> std::thread::Thread {
    let name = if workers == 1 {
        "jaxe XMA decoder".to_string()
    } else {
        format!("jaxe XMA decoder {worker}")
    };
    std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            // Fading voices decode to denormal floats otherwise.
            super::placement::console_float_mode();
            #[cfg(windows)]
            if classed {
                use windows_sys::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
                };
                let class = sound_class();
                // SAFETY: this thread's own priority.
                let set =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }
                        != 0;
                tracing::info!(
                    worker,
                    class,
                    set,
                    "XMA decoder: sound class, time critical"
                );
            } else if priority != 0 {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority};
                // SAFETY: this thread's own priority.
                unsafe { SetThreadPriority(GetCurrentThread(), priority) };
            }
            #[cfg(feature = "diagnostics")]
            if worker == 0 {
                jaxe_gpu::on_report(count::report);
            }
            let adaptive = std::env::var("JAXE_XMA_REFILL").as_deref() == Ok("1");
            let mut busy = Vec::new();
            loop {
                let (_active, shortest_us, pass_us) = xma().pump(&mut busy, worker, workers);
                #[cfg(feature = "diagnostics")]
                let rested = Instant::now();
                // A 256-byte output block lasts 2.7 ms at 48 kHz mono.
                // No voice: sleep until `enable` wakes this decoder (the park token covers
                // an unpark between the scan and here).
                if _active == 0 {
                    std::thread::park();
                } else {
                    let delay = if adaptive {
                        refill_delay_us(shortest_us, pass_us)
                    } else {
                        2_000
                    };
                    std::thread::park_timeout(std::time::Duration::from_micros(delay));
                }
                #[cfg(feature = "diagnostics")]
                if _active > 0 {
                    count::REST_US
                        .fetch_max(rested.elapsed().as_micros() as u64, Ordering::Relaxed);
                }
            }
        })
        .map_or_else(|_| std::thread::current(), |h| h.thread().clone())
}

/// Runs an XMA command; false for one this does not know.
fn xma_command(command: u32, word: impl Fn(usize) -> Option<u32>) -> bool {
    let xma = xma();
    match command {
        ENABLE_XMA => xma.enable(word(0).unwrap_or(u32::MAX)),
        DISABLE_XMA => xma.disable(word(0).unwrap_or(u32::MAX)),
        ENABLE_XMAS | DISABLE_XMAS => {
            for i in 0..xma.slots.len() as u32 {
                if word(i as usize / 32).unwrap_or(0) & (1 << (i % 32)) != 0 {
                    match command {
                        ENABLE_XMAS => xma.enable(i),
                        _ => xma.disable(i),
                    }
                }
            }
        }
        ADVANCE_XMA_READ => {
            sound_thread_seen();
            xma.advance_read(word(0).unwrap_or(u32::MAX), word(1).unwrap_or(0))
        }
        _ => return false,
    }
    true
}

// The audio coprocessor.

const LOAD_FLOWGRAPH: u32 = 1;
const REGISTER_MESSAGES: u32 = 2;
const UNREGISTER_MESSAGES: u32 = 3;

const FLOWGRAPH_COMPLETED: u32 = 0x02;
const COMMAND_COMPLETED: u32 = 0x10;
const DISCONNECTED: u32 = 0x80;

/// Audio frames of 128 samples at 48 kHz.
const FRAMES_PER_SECOND: u64 = 375;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Message {
    kind: u32,
    dropped: u32,
    usec: u32,
    data: [u8; 16],
}

struct State {
    connected: bool,
    /// Message kinds the title registered for.
    mask: u32,
    messages: VecDeque<Message>,
    /// Queue size given to `connect`.
    capacity: usize,
    /// Messages lost to a full queue since the last one queued.
    dropped: u32,
    since: Instant,
}

impl State {
    fn usec(&self) -> u64 {
        self.since.elapsed().as_micros() as u64
    }

    fn frame(&self) -> u32 {
        (self.usec() * FRAMES_PER_SECOND / 1_000_000) as u32
    }

    /// Queues a registered message; a full queue drops it and counts it in
    /// the next one that fits.
    fn post(&mut self, kind: u32, data: &[u8]) {
        if self.mask & kind == 0 {
            return;
        }
        if self.messages.len() >= self.capacity {
            self.dropped = self.dropped.saturating_add(1);
            tracing::trace!(
                kind,
                dropped = self.dropped,
                "audio coprocessor: message dropped"
            );
            return;
        }
        let mut message = Message {
            kind,
            dropped: std::mem::take(&mut self.dropped),
            usec: self.usec() as u32,
            data: [0; 16],
        };
        message.data[..data.len()].copy_from_slice(data);
        self.messages.push_back(message);
    }
}

/// The interface object: its method table, then our state.
#[repr(C)]
pub struct Acp {
    vtable: &'static AcpMethods,
    state: Mutex<State>,
}

#[repr(C)]
struct AcpMethods {
    connect: extern "system" fn(*mut Acp, u32, u32) -> HRESULT,
    disconnect: extern "system" fn(*mut Acp) -> HRESULT,
    submit: extern "system" fn(*mut Acp, u32, u64, u32, *const c_void, u32) -> HRESULT,
    pop_message: extern "system" fn(*mut Acp, *mut Message) -> bool,
    message_count: extern "system" fn(*mut Acp) -> u32,
    release: extern "system" fn(*mut Acp),
}

static ACP_METHODS: AcpMethods = AcpMethods {
    connect,
    disconnect,
    submit,
    pop_message,
    message_count,
    release,
};

fn state(this: *mut Acp) -> MutexGuard<'static, State> {
    // SAFETY: title code calls methods on the object `AcpHalCreate` made,
    // which lives until `release`.
    lock(unsafe { &(*this).state })
}

extern "system" fn connect(this: *mut Acp, commands: u32, messages: u32) -> HRESULT {
    if commands == 0 {
        return E_INVALIDARG;
    }
    let mut state = state(this);
    state.connected = true;
    state.capacity = messages as usize;
    S_OK
}

extern "system" fn disconnect(this: *mut Acp) -> HRESULT {
    let mut state = state(this);
    if !state.connected {
        return E_FAIL;
    }
    state.post(DISCONNECTED, &[]);
    state.connected = false;
    S_OK
}

/// Done at once: message registrations take effect, a flowgraph completes
/// unprocessed, a command with an id is acknowledged, and its notification
/// word is set.
extern "system" fn submit(
    this: *mut Acp,
    command: u32,
    id: u64,
    _frame: u32,
    data: *const c_void,
    notification: u32,
) -> HRESULT {
    #[cfg(feature = "bench")]
    if command == ADVANCE_XMA_READ {
        thread_local! {
            static NOTED: () = {
                // SAFETY: query this thread only.
                let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
                tracing::info!(tid, "XMA mixer thread");
            };
        }
        NOTED.with(|_| {});
    }
    static SEEN: AtomicU64 = AtomicU64::new(0);
    if tracing::enabled!(tracing::Level::DEBUG)
        && command < 64
        && SEEN.load(Ordering::Relaxed) & (1 << command) == 0
        && SEEN.fetch_or(1 << command, Ordering::Relaxed) & (1 << command) == 0
    {
        tracing::debug!(command, "audio coprocessor: first command of this kind");
    }
    let word = |at: usize| -> Option<u32> {
        // SAFETY: the command's data starts with these u32 fields.
        (!data.is_null()).then(|| unsafe { data.cast::<u32>().add(at).read_unaligned() })
    };
    // The state's lock guards the registrations and the message queue,
    // which an XMA command does not touch, so it is not held across one:
    // the title's other calls on the object (its message reads) do not
    // wait behind a context's lock.
    match command {
        REGISTER_MESSAGES => {
            state(this).mask |= word(0).unwrap_or(0);
        }
        UNREGISTER_MESSAGES => {
            state(this).mask &= !word(0).unwrap_or(0);
        }
        LOAD_FLOWGRAPH => {
            let flowgraph = word(1).unwrap_or(0);
            state(this).post(FLOWGRAPH_COMPLETED, &flowgraph.to_le_bytes());
        }
        _ if xma_command(command, word) => {}
        // shortcut: context updates and the other SHAPE units' commands are
        // acknowledged but not carried out; add them when a title sends
        // them (each kind is logged once above).
        _ => {}
    }
    if id != 0 {
        let mut state = state(this);
        let mut done = [0u8; 16];
        done[..4].copy_from_slice(&command.to_le_bytes());
        done[4..12].copy_from_slice(&id.to_le_bytes());
        done[12..].copy_from_slice(&state.frame().to_le_bytes());
        state.post(COMMAND_COMPLETED, &done);
    }
    if notification != 0
        && let Some(word) = heap_unmap(notification)
    {
        // SAFETY: a u32 in a heap block, which the title reads as volatile.
        unsafe { word.cast::<u32>().write_volatile(1) };
    }
    S_OK
}

extern "system" fn pop_message(this: *mut Acp, out: *mut Message) -> bool {
    let Some(message) = state(this).messages.pop_front() else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the title passes room for one message.
        unsafe { out.write_unaligned(message) };
    }
    true
}

extern "system" fn message_count(this: *mut Acp) -> u32 {
    state(this).messages.len() as u32
}

extern "system" fn release(this: *mut Acp) {
    // SAFETY: made by `AcpHalCreate` with `Box::into_raw`; released once.
    drop(unsafe { Box::from_raw(this) });
}

pub extern "system" fn AcpHalCreate(out: *mut *mut Acp) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let acp = Box::new(Acp {
        vtable: &ACP_METHODS,
        state: Mutex::new(State {
            connected: false,
            mask: 0,
            messages: VecDeque::new(),
            capacity: 0,
            dropped: 0,
            since: Instant::now(),
        }),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(acp)) };
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "audio",
        dlls: &["acphal.dll"],
        exports: vec![
            hle_export!(AcpHalAllocateShapeContexts),
            hle_export!(AcpHalReleaseShapeContexts),
            hle_export!(AcpHalCreate),
            hle_export!(ApuAlloc),
            hle_export!(ApuCreateHeap),
            hle_export!(ApuFree),
            hle_export!(ApuIsVirtualAddressValid),
            hle_export!(ApuMapApuAddress),
            hle_export!(ApuMapVirtualAddress),
        ],
    }
}

#[test]
fn pcm_block_matches_popping_across_wraps_and_tails() {
    for n in [0, 1, 2, 63, 127, 128, 129, 255, 260] {
        for split in 1..=n.max(1) {
            let mut pcm = VecDeque::with_capacity(512);
            let start = pcm.capacity() - split;
            pcm.resize(start, 0i16);
            pcm.extend((0..split.min(n)).map(|j| (j * 1937 + 7) as i16));
            pcm.drain(..start);
            pcm.extend((split..n).map(|j| (j * 1937 + 7) as i16));
            if n > 0 && split % 3 == 0 {
                pcm[split - 1] = i16::MIN;
            }
            assert_eq!(pcm.as_slices().0.len(), split.min(n));
            let mut reference = pcm.clone();
            let mut expected = [0; BLOCK_BYTES];
            let mut got = [0xff; BLOCK_BYTES];
            let initial = if split % 2 == 0 { 31000 } else { 0 };
            let mut peak = initial;
            for pair in expected.as_chunks_mut::<2>().0 {
                let v = reference.pop_front().unwrap_or(0);
                pair.copy_from_slice(&v.to_le_bytes());
                peak = peak.max(v.saturating_abs());
            }
            assert_eq!(write_pcm_block(&mut pcm, initial, &mut got), peak);
            assert_eq!(got, expected);
            assert_eq!(pcm, reference);
        }
    }
}

#[cfg(test)]
mod shared_word_tests {
    use super::Context;
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

    /// The title marks an input ready and takes the mark back, over and over,
    /// while the decoder moves its write block in the same word. Neither may
    /// undo the other's bits. After larp #1429 by gamingwithhomie
    /// (GPL-3.0-or-later).
    #[test]
    fn moving_the_write_block_keeps_the_input_the_title_just_marked() {
        const READY: u32 = 1 << 21;
        const TURNS: u32 = 400_000;
        let words: [AtomicU32; 16] = Default::default();
        let (done, both) = (AtomicBool::new(false), Barrier::new(2));
        let lost = std::thread::scope(|threads| {
            let title = threads.spawn(|| {
                both.wait();
                let lost = (0..TURNS)
                    .filter(|turn| {
                        (words[0].fetch_xor(READY, Relaxed) & READY != 0) != (turn % 2 == 1)
                    })
                    .count();
                done.store(true, Relaxed);
                lost
            });
            let context = Context(words[0].as_ptr());
            both.wait();
            let mut write = 0;
            while !done.load(Relaxed) {
                write = (write + 1) % 32;
                context.set_field(0, 27, 5, write);
                assert_eq!(
                    context.field(0, 27, 5),
                    write,
                    "the title touches no bit of the decoder's"
                );
            }
            title.join().unwrap()
        });
        assert_eq!(
            lost, 0,
            "of {TURNS} changes of the title's bit, so many were undone"
        );
    }
}

#[cfg(test)]
mod input_order_tests {
    use super::*;

    /// A packet of padding with a silent mono frame of 31 bits at each bit of `starts`.
    fn packet(starts: &[usize]) -> Vec<u8> {
        let mut data = vec![0xffu8; xma::PACKET_BYTES];
        data[..4].copy_from_slice(&((starts.len() as u32) << 26).to_be_bytes());
        for &at in starts {
            // Its length in 15 bits, one subframe of 512 samples, no gain, nothing coded.
            let frame = 31u32 << 16 | 0b10 << 14;
            for i in 0..31 {
                let (byte, bit) = ((at + i) / 8, 0x80u8 >> ((at + i) % 8));
                data[byte] = data[byte] & !bit | if frame >> (30 - i) & 1 != 0 { bit } else { 0 };
            }
        }
        data
    }

    /// The title fills a used-up input again before the next frame is decoded (the ring was
    /// full): the piece that already waits in the other input is played first. After larp
    /// #1683 by gamingwithhomie (GPL-3.0-or-later).
    #[test]
    fn an_input_filled_again_waits_behind_the_one_already_there() {
        let (mut ptr, mut apu) = (std::ptr::null_mut(), 0);
        let size = 2 * xma::PACKET_BYTES as u32;
        assert_eq!(ApuAlloc(&mut ptr, &mut apu, size, 2048, 0), S_OK);
        // The first input holds three frames, the other one: the read position after a
        // frame tells which of the two was read.
        let input = heap_bytes(apu, size as usize).unwrap();
        input[..xma::PACKET_BYTES].copy_from_slice(&packet(&[32, 63, 94]));
        input[xma::PACKET_BYTES..].copy_from_slice(&packet(&[32]));
        for first in [0, 1] {
            let second = 1 - first;
            let mut words = [0u32; 16];
            let context = Context(words.as_mut_ptr());
            context.set_field(0, 0, 12, 1);
            context.set_field(1, 0, 12, 1);
            context.set_field(0, 20, 2, 0b11);
            context.set_field(1, 27, 2, 3);
            context.set_field(4, 31, 1, first);
            context.set_field(5 + first as usize, 0, 31, apu);
            context.set_field(5 + second as usize, 0, 31, apu + xma::PACKET_BYTES as u32);
            let mut voice = Voice {
                decoder: None,
                pcm: VecDeque::new(),
                skip: 0,
                ended: false,
                trace: Trace {
                    since: Instant::now(),
                    produced: 0,
                    frames: 0,
                    bad_frames: 0,
                    peak: 0,
                    ended_ms: None,
                    stall_said: false,
                },
            };
            for at in [63, 94, 0] {
                assert!(decode(context, &mut voice));
                assert_eq!(context.field(2, 0, 26), at);
            }
            assert_eq!(context.field(0, 20, 2), 1 << second);

            context.set_field(0, 20 + first, 1, 1);
            assert!(decode(context, &mut voice));
            assert_eq!(context.field(0, 20, 2), 1 << first, "the waiting input is read first");
            assert!(decode(context, &mut voice));
            assert_eq!(context.field(2, 0, 26), 63, "then the one filled after it");
            assert_eq!((voice.trace.frames, voice.trace.bad_frames), (5, 0));
        }
        ApuFree(ptr);
    }
}

#[cfg(test)]
mod xma_threads_tests {
    use super::parse_xma_threads as parse;

    #[test]
    fn default_and_bounds() {
        assert_eq!(parse(None), 1);
        assert_eq!(parse(Some("")), 1);
        assert_eq!(parse(Some("bad")), 1);
        assert_eq!(parse(Some("0")), 1);
        assert_eq!(parse(Some(" 4 ")), 4);
        assert_eq!(parse(Some("8")), 8);
        assert_eq!(parse(Some("50")), 8);
    }
}
