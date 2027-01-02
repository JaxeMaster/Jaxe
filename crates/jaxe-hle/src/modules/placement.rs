//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `JAXE_CORES` says what is done:
//! - Unset: split only matched, whole L3 domains on uniform cores.
//!   Let the OS place workers on asymmetric or incomplete layouts.
//! - `split_l3`: assign the title's task and recording pools to
//!   separate L3 domains. Leave mixed masks and other threads unrestricted.
//! - `fast`: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated console units (storage, XMA), and
//!   the host libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`jaxe_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing.
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `free`: nothing is bound and no mask is passed on.
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

mod topology;
use topology::Topology;

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .take(len as usize)
        .collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    (at == bytes.len()).then_some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n]
        .iter()
        .rev()
        .fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in described(CORE).ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// Opt-in single-CCD L3 domain pinning on symmetric multi-CCD CPUs
/// (`JAXE_CCD_SINGLE=1`, off by default).
fn single_ccd_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = matches!(
            std::env::var("JAXE_CCD_SINGLE").ok().as_deref().map(str::trim),
            Some("1" | "on" | "ON" | "true" | "TRUE")
        );
        if on {
            tracing::info!("thread placement: JAXE_CCD_SINGLE=1; symmetric multi-CCD hosts pin to one L3 domain");
        }
        on
    })
}

/// Processors under the largest L3 cache(s), restricted to the fastest core
/// class. When `pin_single` is enabled on symmetric multi-CCD CPUs, picks
/// the lowest-numbered L3 domain that holds at least [`CONSOLE_PROCESSORS`]
/// logical processors instead of unioning all equal-sized domains.
fn largest_cache_mask(caches: &[(u64, u64)], fast: u64, pin_single: bool) -> u64 {
    let largest = caches
        .iter()
        .filter(|(_, mask)| *mask & fast != 0)
        .map(|(size, _)| *size)
        .max();
    let Some(largest) = largest else {
        return 0;
    };
    let mut masks: Vec<u64> = caches
        .iter()
        .filter(|(size, mask)| *size == largest && *mask & fast != 0)
        .map(|(_, mask)| *mask & fast)
        .collect();
    masks.sort_unstable();
    masks.dedup();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if pin_single
        && masks.len() > 1
        && let Some(mask) = masks
            .iter()
            .copied()
            .find(|mask| mask.count_ones() >= CONSOLE_PROCESSORS as u32)
    {
        return mask;
    }
    masks.into_iter().fold(0, |all, mask| all | mask)
}

/// Preferred processors in `fast` mode. Only consider cores the process can use.
fn better(host: &Topology) -> u64 {
    let fast = host.fastest();
    let under = largest_cache_mask(&host.caches, fast, single_ccd_on());
    if under == 0 { fast } else { under }
}

/// Fewest processors the title's threads are bound to (`fast`); fewer better ones bind nothing.
const MIN_BOUND: u32 = 12;

/// What `JAXE_CORES` asks for (the module's text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    SplitL3,
    Fast,
    Title,
    Free,
}

fn topology() -> Option<&'static Topology> {
    static HOST: OnceLock<Option<Topology>> = OnceLock::new();
    HOST.get_or_init(|| {
        let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
        let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
        let (mut allowed, mut system) = (0usize, 0usize);
        if get(process, &mut allowed, &mut system) == 0 || allowed == 0 {
            return None;
        }
        let cores = classed_cores().ok()?;
        let caches = described(CACHE).unwrap_or_default();
        Topology::from_records(allowed as u64, cores, &caches)
    }).as_ref()
}

/// Count physical cores in the fastest class visible to the process.
/// SMT siblings share a record, including when affinity hides a sibling.
pub(super) fn fast_core_count() -> Option<usize> {
    let host = topology()?;
    let fast = host.fastest();
    Some(host.cores.iter().filter(|(_, mask)| mask & fast != 0).count())
}

/// The mode, read when first asked (by [`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let host = topology();
        let asked = std::env::var("JAXE_CORES").ok();
        let (mode, reason) = match asked.as_deref().map(str::trim) {
            Some("split_l3") => (Mode::SplitL3, "explicit"),
            Some("title") => (Mode::Title, "explicit"),
            Some("free") => (Mode::Free, "explicit"),
            Some("fast") => (Mode::Fast, "explicit"),
            None => match host {
                Some(h) if h.caches.len() > 2 && single_ccd_on() => {
                    (Mode::Fast, "single CCD requested")
                }
                Some(h) => h.automatic(),
                None => (Mode::Free, "unknown or multi-group topology"),
            },
            Some(other) => {
                tracing::warn!("thread placement: unknown JAXE_CORES={other}; fast is used");
                (Mode::Fast, "unrecognized setting")
            }
        };
        if let Some(h) = host {
            tracing::info!(
                ?mode, reason, allowed = listed(h.allowed), physical = h.cores.len(),
                logical = h.allowed.count_ones(), fastest = listed(h.fastest()),
                l3_bytes_and_masks = ?h.caches,
                "thread placement: CPU topology"
            );
        } else {
            tracing::info!(?mode, reason, "thread placement: single-group CPU topology unavailable");
        }
        mode
    })
}

/// Reads the mode and, in [`Mode::Fast`], which processors threads are
/// bound to, and has the layer's frame threads bound and optionally raised
/// as they start ([`frame_thread`]). Called once, before any title code runs.
pub fn start() {
    if mode() == Mode::SplitL3 && split_l3_present_core() != 0 {
        jaxe_gpu::on_title_present(place_present);
    }
    if bound_to().is_some() || recording_on() {
        jaxe_gpu::on_frame_thread(frame_thread);
    }
    if bound_to().is_some() {
        #[cfg(feature = "diagnostics")]
        jaxe_gpu::on_report(report);
    }
}

/// The processors the title's threads and the layer's frame threads are
/// bound to (the module's text): in [`Mode::Fast`] the host's better cores
/// within the process's processors, where they are fewer than those;
/// otherwise none, and nothing is bound.
fn bound_to() -> Option<usize> {
    static BOUND: OnceLock<Option<usize>> = OnceLock::new();
    *BOUND.get_or_init(|| if mode() == Mode::Fast { chosen() } else { None })
}

fn chosen() -> Option<usize> {
    let host = topology()?;
    let allowed = host.allowed;
    let wanted = better(host);
    if wanted == 0 || wanted == allowed {
        tracing::info!(
            processors = listed(allowed),
            "thread placement: the host's cores are all alike to the process; nothing is bound"
        );
        return None;
    }
    // The console gives the title 14 processors: squeezed onto fewer (a laptop's four fast cores, Core Ultra 5
    // class) its threads queue behind each other and the game stutters; the host's scheduler does better with all.
    if wanted.count_ones() < MIN_BOUND {
        tracing::info!(
            better = listed(wanted),
            "thread placement: the host's better cores are too few for the title's threads; nothing is bound"
        );
        return None;
    }
    tracing::info!(
        bound = listed(wanted),
        free = listed(allowed),
        "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
         as each starts; every other thread (pipeline compiles, the layer's writers, storage and XMA, the host \
         libraries' threads) runs on all of the process's processors"
    );
    Some(wanted as usize)
}

/// Whose a bound thread is.
#[derive(Clone, Copy)]
enum Side {
    Title,
    Layer,
}

/// Threads bound so far: the title's, the layer's frame threads; and binds
/// the host refused.
static BOUND_THREADS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Binds `thread` to [`bound_to`]'s processors, if any.
fn bind(thread: *mut c_void, side: Side) {
    let Some(mask) = bound_to() else { return };
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(thread, mask) == 0 {
        if BOUND_THREADS[2].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// MXCSR's flush-to-zero (results) and denormals-are-zero (inputs) bits.
const FTZ_DAZ: u32 = 0x8000 | 0x0040;

/// Whether title threads get [`FTZ_DAZ`]: on unless `JAXE_DENORMALS=keep`.
fn flush_denormals() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let keep = std::env::var("JAXE_DENORMALS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("keep"));
        tracing::info!(
            flush = !keep,
            "title threads: denormal floats flushed to zero as on the console (JAXE_DENORMALS=keep turns it off)"
        );
        !keep
    })
}

/// Sets flush-to-zero and denormals-are-zero on the calling thread, as the
/// console runs title code. A Windows thread starts with both off, and the
/// title's audio (reverb tails, filters and voices fading out) then decays
/// into denormal floats, which the processor handles 10 to 100 times
/// slower: the more tails a session has left decaying, the more CPU the
/// mixer needs, until it misses its 5 ms blocks and the sound crackles
/// (after 20 to 30 minutes of play, the CPU time rising all the while).
pub fn console_float_mode() {
    if !flush_denormals() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut csr = 0u32;
        // SAFETY: reads and writes this thread's SSE control word; only the
        // two denormal bits change.
        unsafe {
            std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack));
            csr |= FTZ_DAZ;
            std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr, options(nostack));
        }
    }
}

/// A title thread's start routine and its parameter, for [`title_start`].
struct Start {
    start: extern "system" fn(*mut c_void) -> u32,
    parameter: *mut c_void,
}

/// Where a title image's new thread starts: the console's floating point
/// mode first, then the title's own start routine.
extern "system" fn title_start(start: *mut c_void) -> u32 {
    // SAFETY: made by `CreateThread` below with `Box::into_raw`, for this
    // thread alone.
    let Start { start, parameter } = *unsafe { Box::from_raw(start.cast::<Start>()) };
    console_float_mode();
    start(parameter)
}

/// Bind the calling title thread to its selected processors.
pub fn title_thread() {
    console_float_mode();
    bind(current_thread(), Side::Title);
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`jaxe_gpu::on_frame_thread`), also raised to the task workers' priority
/// when `JAXE_RECORD_PRIORITY=1` is set ([`raise_frame_thread`]).
fn frame_thread() {
    console_float_mode();
    bind(current_thread(), Side::Layer);
    raise_frame_thread();
}

/// Raises the calling layer frame thread (relay, helper, lander, memory value
/// watcher, shadow refresh workers, texture thread, frame pacer) to
/// `THREAD_PRIORITY_HIGHEST` when `JAXE_RECORD_PRIORITY=1` is enabled, so
/// the title's task workers do not preempt the render-to-present chain.
fn raise_frame_thread() {
    if !recording_on() {
        return;
    }
    let set =
        host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32);
    if set(current_thread(), PRIORITY_HIGHEST) == 0 {
        if RAISED[1].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "frame threads: the host refused to raise one's priority"
            );
        }
        return;
    }
    if RAISED[2].fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            "frame threads: raised to the task workers' priority (highest) as each starts (JAXE_RECORD_PRIORITY)"
        );
    }
}

/// The report's line, when threads were bound since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    static SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let now: [u64; 3] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: bound to the better cores so far: {} title threads, {} of the layer's frame threads; \
         {} binds refused",
        now[0],
        now[1],
        now[2]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

const STACK_RESERVATION: u32 = 0x0001_0000;

fn thread_stack(stack: usize, flags: u32, minimum: Option<usize>) -> (usize, u32) {
    // A nonzero size without STACK_SIZE_PARAM_IS_A_RESERVATION specifies
    // initial commit. Preserve that contract even when the trial is on.
    match minimum {
        Some(bytes) if stack == 0 || flags & STACK_RESERVATION != 0 => {
            (stack.max(bytes), flags | STACK_RESERVATION)
        }
        _ => (stack, flags),
    }
}

#[test]
fn stack_floor_preserves_explicit_commit_suspension_and_larger_reserves() {
    let floor = Some(4 << 20);
    let reserved = CREATE_SUSPENDED | STACK_RESERVATION;
    assert_eq!(thread_stack(0, CREATE_SUSPENDED, floor), (4 << 20, reserved));
    assert_eq!(thread_stack(1 << 20, reserved, floor), (4 << 20, reserved));
    assert_eq!(thread_stack(8 << 20, reserved, floor), (8 << 20, reserved));
    assert_eq!(thread_stack(4096, 0, floor), (4096, 0));
    assert_eq!(thread_stack(0, 0, None), (0, 0));
}

/// A title image's new thread, bound where the title's threads run (the
/// module's text) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended.
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let (stack, flags) = thread_stack(stack, flags, jaxe_core::config::title_stack_reserve());
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    // The title's start routine behind ours, which sets the console's
    // floating point mode first ([`title_start`]).
    let (start, parameter, wrapped) = if !start.is_null() && flush_denormals() {
        // SAFETY: the title passes a thread start routine.
        let routine = unsafe {
            std::mem::transmute::<*const c_void, extern "system" fn(*mut c_void) -> u32>(start)
        };
        let wrapped = Box::into_raw(Box::new(Start {
            start: routine,
            parameter,
        }));
        (
            title_start as *const c_void,
            wrapped.cast::<c_void>(),
            Some(wrapped),
        )
    } else {
        (start, parameter, None)
    };
    let free_if_not_made = |thread: *mut c_void| {
        if thread.is_null()
            && let Some(wrapped) = wrapped
        {
            // SAFETY: no thread was made to take it.
            drop(unsafe { Box::from_raw(wrapped) });
        }
        thread
    };
    if bound_to().is_none() {
        return free_if_not_made(create(attributes, stack, start, parameter, flags, id));
    }
    let thread = free_if_not_made(create(
        attributes,
        stack,
        start,
        parameter,
        flags | CREATE_SUSPENDED,
        id,
    ));
    if thread.is_null() {
        return thread;
    }
    bind(thread, Side::Title);
    if flags & CREATE_SUSPENDED == 0 {
        host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread);
    }
    thread
}

/// A title image's mask for a thread: in [`Mode::Fast`] not passed on (the
/// module's text; the answer is the mask the thread is taken to have, the
/// better cores); in the other modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match bound_to() {
        Some(bound) => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            bound
        }
        None => {
            host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(
                thread, mask,
            )
        }
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found
        .iter()
        .map(|core| core.0)
        .max()
        .ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found
        .iter()
        .filter(|core| core.0 == fastest && core.1 != 0)
        .map(|core| core.1)
        .collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first {
            format!("{first}")
        } else {
            format!("{first}-{}", n - 1)
        });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS)
                .filter(|k| mask >> k & 1 == 1)
                .fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(
            console = listed(mask),
            "thread placement: the title places a thread on console processors; not passed on"
        ),
    }
}

/// Console processors the title assigns to its command-list recording
/// threads (processors 8 to 12), apart from its task workers (0 to 7).
const RECORDING_PROCESSORS: u64 = 0x1F00;

// Keep the full set of SMT siblings in each pool. Windows can balance
// within each CCD without migrating the shared recording state across L3s.
fn split_l3_pools() -> Option<[u64; 2]> {
    static POOLS: OnceLock<Option<[u64; 2]>> = OnceLock::new();
    *POOLS.get_or_init(|| {
        let [a, b] = topology()?.split_masks()?;
        tracing::info!(tasks = listed(a), recording = listed(b), "Split L3 thread pools");
        Some([a, b])
    })
}

/// Leave a whole core on the first CCD out of the task pool so the
/// presenting thread can run between submissions without crossing CCDs.
/// Other Windows processes and non-title threads retain normal placement.
fn split_l3_present_core() -> u64 {
    static CORE_MASK: OnceLock<u64> = OnceLock::new();
    *CORE_MASK.get_or_init(|| {
        if !std::env::var_os("JAXE_L3_RENDER_CORE").is_some_and(|s| s == "1") {
            return 0;
        }
        let Some([tasks, _]) = split_l3_pools() else {
            return 0;
        };
        let Some(host) = topology() else { return 0 };
        host.cores
            .iter()
            .rev()
            .map(|&(_, m)| m)
            .find(|&m| m.count_ones() == 2 && m & tasks == m)
            .unwrap_or(0)
    })
}

fn place_present() {
    let mask = split_l3_present_core() as usize;
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(current_thread(), mask) == 0 {
        tracing::warn!(mask, "Split L3 presentation affinity refused");
    } else {
        tracing::info!(processors = listed(mask as u64), "Split L3 presentation core");
    }
}

fn split_l3_pool(mask: u64, pools: Option<[u64; 2]>) -> Placed {
    match pools {
        Some([tasks, _]) if mask != 0 && mask & !0xff == 0 => Placed::Host(tasks),
        Some([_, rec]) if mask != 0 && mask & !RECORDING_PROCESSORS == 0 => Placed::Host(rec),
        _ => Placed::Dropped,
    }
}

/// Keep the five busiest primary jobs on the local die. Give each of the
/// remaining workers one extra physical core, with local fallback if the
/// recording pool is busy. Keep the two SMT siblings together in all masks.
struct BurstPlan {
    local: u64,
    cores: [u64; 8],
}

impl BurstPlan {
    fn new([tasks, recording]: [u64; 2], present: u64, cores: &[(u8, u64)]) -> Option<Self> {
        if tasks & recording != 0 || present.count_ones() != 2 || present & tasks != present {
            return None;
        }
        let local = tasks & !present;
        let mut preferred = [0; 8];
        let mut seen = 0u64;
        for (pool, slots) in [(local, 0..5), (recording, 5..8)] {
            let mut matching = cores.iter().map(|&(_, m)| m).filter(|m| m & pool != 0);
            for slot in slots {
                let mask = matching.next()?;
                if mask.count_ones() != 2 || mask & pool != mask || seen & mask != 0 {
                    return None;
                }
                preferred[slot] = mask;
                seen |= mask;
            }
        }
        if seen & local != local {
            return None;
        }
        Some(Self {
            local,
            cores: preferred,
        })
    }

    fn worker(&self, rank: usize) -> Option<(u64, u32)> {
        let core = *self.cores.get(rank)?;
        Some((self.local | core, core.trailing_zeros()))
    }
}

/// Distribute worker preferences across physical cores before reusing
/// sibling processors. Keep the whole cache domain available to Windows.
fn preferred_order(pool: u64, cores: &[(u8, u64)]) -> Option<Vec<u32>> {
    let mut group = Vec::new();
    let mut seen = 0u64;
    for &(_, mask) in cores {
        let local = mask & pool;
        if local == 0 {
            continue;
        }
        if seen & local != 0 {
            return None;
        }
        group.push(local);
        seen |= local;
    }
    if pool == 0 || seen != pool {
        return None;
    }
    let mut order = Vec::new();
    while order.len() < pool.count_ones() as usize {
        for mask in &mut group {
            if *mask != 0 {
                order.push(mask.trailing_zeros());
                *mask &= *mask - 1;
            }
        }
    }
    Some(order)
}

fn local_worker(thread: *mut c_void, mask: usize) -> Option<(u64, u32)> {
    static LAYOUT: OnceLock<Option<[(u64, Vec<u32>); 2]>> = OnceLock::new();
    static IDS: Mutex<[Vec<u32>; 2]> = Mutex::new([Vec::new(), Vec::new()]);
    if mode() != Mode::SplitL3 || mask == 0 {
        return None;
    }
    let pool = if mask == 0xff {
        0
    } else if (mask as u64) & !RECORDING_PROCESSORS == 0 {
        1
    } else {
        return None;
    };
    let layout = LAYOUT.get_or_init(|| {
        if std::env::var("JAXE_L3_SPREAD").as_deref() != Ok("1") {
            return None;
        }
        let [tasks, recording] = split_l3_pools()?;
        let tasks = tasks & !split_l3_present_core();
        let cores = &topology()?.cores;
        Some([
            (tasks, preferred_order(tasks, cores)?),
            (recording, preferred_order(recording, cores)?),
        ])
    }).as_ref()?;
    let (domain, order) = &layout[pool];
    let id = host!("kernel32.dll", "GetThreadId": extern "system" fn(*mut c_void) -> u32)(thread);
    if id == 0 {
        return None;
    }
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    let workers = &mut ids[pool];
    let rank = workers.iter().position(|&old| old == id).unwrap_or_else(|| {
        workers.push(id);
        workers.len() - 1
    });
    Some((*domain, order[rank % order.len()]))
}

#[cfg(test)]
#[test]
fn prefer_distinct_cores_before_siblings_with_sparse_affinity() {
    let cores = &[(0, 0b010001), (0, 0b100010), (0, 0b001100)];
    assert_eq!(preferred_order(0b111111, cores), Some(vec![0, 1, 2, 4, 5, 3]));
    assert_eq!(preferred_order(0b111100, cores), Some(vec![4, 5, 2, 3]));
    assert_eq!(preferred_order(0, cores), None);
    assert_eq!(preferred_order(1 << 8, cores), None);
    assert_eq!(preferred_order(3, &[(0, 1), (0, 3)]), None);
}

fn burst_worker(thread: *mut c_void, mask: usize) -> Option<(u64, u32)> {
    static PLAN: OnceLock<Option<BurstPlan>> = OnceLock::new();
    static WORKERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    if mask != 0xff || mode() != Mode::SplitL3 {
        return None;
    }
    let plan = PLAN
        .get_or_init(|| {
            if std::env::var("JAXE_L3_BURST").as_deref() != Ok("1") {
                return None;
            }
            BurstPlan::new(split_l3_pools()?, split_l3_present_core(), &topology()?.cores)
        })
        .as_ref()?;
    let tid = host!("kernel32.dll", "GetThreadId": extern "system" fn(*mut c_void) -> u32)(thread);
    if tid == 0 {
        return None;
    }
    let mut ids = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    let rank = ids.iter().position(|&id| id == tid).unwrap_or(ids.len());
    let worker = plan.worker(rank)?;
    if rank == ids.len() {
        ids.push(tid);
    }
    Some(worker)
}

/// `THREAD_PRIORITY_HIGHEST`.
const PRIORITY_HIGHEST: i32 = 2;

/// Threads raised so far: title recording threads, refused raises, and
/// layer frame threads.
static RAISED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Opt-in priority boost for recording threads and layer frame threads
/// (`JAXE_RECORD_PRIORITY=1`, off by default).
fn recording_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = matches!(
            std::env::var("JAXE_RECORD_PRIORITY").ok().as_deref().map(str::trim),
            Some("1" | "on" | "ON" | "true" | "TRUE")
        );
        if on {
            tracing::info!(
                "recording and frame threads: JAXE_RECORD_PRIORITY=1; raising to task workers' priority (highest)"
            );
        }
        on
    })
}

/// Raises a thread placed strictly on the console's recording processors
/// (8 to 12) to `THREAD_PRIORITY_HIGHEST` when `JAXE_RECORD_PRIORITY=1`.
/// On the console recording threads and task workers run on disjoint cores so
/// their Windows priorities never collide; on a PC they share cores and
/// highest-priority task workers preempt normal-priority recording threads.
fn recording_priority(thread: *mut c_void, mask: u64) {
    if !recording_on() || mask == 0 || mask & !RECORDING_PROCESSORS != 0 {
        return;
    }
    let set =
        host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32);
    if set(thread, PRIORITY_HIGHEST) == 0 {
        if RAISED[1].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "recording threads: the host refused to raise one's priority"
            );
        }
        return;
    }
    if RAISED[0].fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            console = listed(mask),
            "recording threads: raised to the task workers' priority (highest) (JAXE_RECORD_PRIORITY)"
        );
    }
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    recording_priority(thread, asked.mask as u64);
    let burst = burst_worker(thread, asked.mask).or_else(|| local_worker(thread, asked.mask));
    let placed = match (mode(), burst) {
        (Mode::Title, _) => placed(asked.mask as u64),
        (Mode::SplitL3, Some((mask, _))) => Placed::Host(mask),
        (Mode::SplitL3, None) => split_l3_pool(
            asked.mask as u64,
            split_l3_pools().map(|[a, b]| [a & !split_l3_present_core(), b]),
        ),
        _ => Placed::Dropped,
    };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity {
                mask: mask as usize,
                ..asked
            };
            let done = set(thread, &host, previous);
            if done != 0
                && let Some((_, preferred)) = burst
            {
                let ideal = host!("kernel32.dll", "SetThreadIdealProcessor": extern "system" fn(*mut c_void, u32) -> u32);
                let accepted = ideal(thread, preferred) != u32::MAX;
                tracing::info!(mask, preferred, accepted, "Worker processor preference");
            }
            #[cfg(feature = "bench")]
            if mode() == Mode::SplitL3 {
                let tid = host!("kernel32.dll", "GetThreadId": extern "system" fn(*mut c_void) -> u32)(
                    thread,
                );
                tracing::info!(tid, console = asked.mask, mask, "Split L3 pool assignment");
            }
            if mode() == Mode::SplitL3 && done == 0 {
                tracing::warn!(mask, "Split L3 placement refused");
            }
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            said(asked.mask as u64, None, true);
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

/// The title's own `SetThreadPriority`: the priority it asks for is held at
/// above normal at most (`JAXE_TITLE_PRIO_CLAMP=1`), so that the threads it
/// lifts to the highest cannot crowd out the ones it waits for - the
/// priority inversion that cost the reference 13-28 % of its frames over
/// 50 ms on a 6-core host (2 % with the clamp). Time critical (15) and the
/// background mode calls pass as asked.
pub extern "system" fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32 {
    let priority = if let Some(maximum) = title_prio_clamp() {
        clamped_title_priority(priority, maximum)
    } else {
        priority
    };
    let set =
        host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32);
    set(thread, priority)
}

/// The title's `SetProcessPriorityBoost`: it turns the priority boost off for
/// the whole process once at start, our host threads included.
/// `JAXE_PRIORITY_BOOST=keep` answers "done" to a disable without passing it
/// on, so the boost stays as on any Windows process; enabling passes through.
pub extern "system" fn SetProcessPriorityBoost(process: *mut c_void, disable: i32) -> i32 {
    static KEEP: OnceLock<bool> = OnceLock::new();
    let keep = *KEEP.get_or_init(|| {
        std::env::var("JAXE_PRIORITY_BOOST").is_ok_and(|v| v.trim().eq_ignore_ascii_case("keep"))
    });
    if keep && disable != 0 {
        tracing::info!("priority boost: the title's disable is not passed on (JAXE_PRIORITY_BOOST=keep)");
        return 1;
    }
    let set = host!("kernel32.dll", "SetProcessPriorityBoost": extern "system" fn(*mut c_void, i32) -> i32);
    set(process, disable)
}

/// Preserve the existing above-normal clamp. JustCity faa9574a found
/// a lower limit useful on the i5-13500H. Keep '0' as the existing opt-out.
fn title_limit(value: Option<&str>) -> Option<i32> {
    match value.map(str::trim) {
        Some("1" | "on" | "true") => Some(1),
        Some("normal") => Some(0),
        _ => None,
    }
}

fn title_prio_clamp() -> Option<i32> {
    static LIMIT: OnceLock<Option<i32>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let limit = title_limit(std::env::var("JAXE_TITLE_PRIO_CLAMP").ok().as_deref());
        if let Some(maximum) = limit {
            tracing::info!(maximum, "title thread priority limit (JAXE_TITLE_PRIO_CLAMP)");
        }
        limit
    })
}

/// Keep time-critical audio and background mode begin/end unchanged.
fn clamped_title_priority(priority: i32, maximum: i32) -> i32 {
    match priority {
        15 | 0x10000 | 0x20000 => priority,
        _ => priority.min(maximum),
    }
}

#[test]
fn title_limit_keeps_special_and_lower_priorities() {
    assert_eq!(title_limit(None), None);
    assert_eq!(title_limit(Some("0")), None);
    assert_eq!(title_limit(Some("normal")), Some(0));
    for switch in ["1", "on", "true"] {
        assert_eq!(title_limit(Some(switch)), Some(1));
    }
    for limit in [0, 1] {
        assert_eq!(clamped_title_priority(2, limit), limit);
        for keep in [-15, -1, 0, 15, 0x10000, 0x20000] {
            assert_eq!(clamped_title_priority(keep, limit), keep);
        }
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        exports: vec![
            hle_export!(SetThreadGroupAffinity),
            hle_export!(SetThreadAffinityMask),
            hle_export!(CreateThread),
            hle_export!(SetThreadPriority),
            hle_export!(SetProcessPriorityBoost),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::{CONSOLE_PROCESSORS, Placed, largest_cache_mask, split_l3_pool};

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn title_start_forwards_parameter_and_sets_only_denormal_flags() {
        fn read() -> u32 {
            let mut csr = 0u32;
            // SAFETY: stmxcsr writes a single u32 to this local.
            unsafe { std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack)) };
            csr
        }
        extern "system" fn check(parameter: *mut std::ffi::c_void) -> u32 {
            read() ^ (parameter as usize as u32)
        }
        std::thread::spawn(|| {
            let parameter = std::ptr::without_provenance_mut(42);
            let boxed = Box::new(super::Start {
                start: check,
                parameter,
            });
            let flags = if super::flush_denormals() {
                super::FTZ_DAZ
            } else {
                0
            };
            let expected = read() | flags;
            let actual = super::title_start(Box::into_raw(boxed).cast()) ^ 42;
            // Ignore the six cumulative arithmetic exception status flags.
            assert_eq!(expected & !63, actual & !63);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn physical_worker_preferences_exclude_the_present_core() {
        let cores: Vec<_> = (0..12).map(|i| (0, 3u64 << (2 * i))).collect();
        let plan = super::BurstPlan::new([0xfff, 0xfff000], 0xc00, &cores).unwrap();
        let mut preferred = 0;
        for i in 0..8 {
            let (mask, p) = plan.worker(i).unwrap();
            assert_eq!(mask & 0xfff, 0x3ff);
            assert_eq!(mask.count_ones(), if i < 5 { 10 } else { 12 });
            assert_eq!(mask & (3 << p), 3 << p);
            assert_eq!(preferred & (3 << p), 0);
            preferred |= 3u64 << p;
        }
        assert!(plan.worker(8).is_none());
        assert!(super::BurstPlan::new([0xfff, 0xfff000], 0x800, &cores).is_none());
        assert!(super::BurstPlan::new([0xfff, 0xfff000], 0xc00, &cores[..7]).is_none());
    }

    #[test]
    fn split_l3_only_places_known_worker_pools() {
        let pools = Some([0xfff, 0xfff000]);
        assert!(matches!(split_l3_pool(0x10, pools), Placed::Host(0xfff)));
        assert!(matches!(split_l3_pool(0x1f00, pools), Placed::Host(0xfff000)));
        for mask in [0, 0x101, 0x2000, 0xffff] {
            assert!(matches!(split_l3_pool(mask, pools), Placed::Dropped));
        }
        assert!(matches!(split_l3_pool(0xff, None), Placed::Dropped));
    }

    #[test]
    fn symmetric_l3_domains_choose_one_when_enabled() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, second), (32, first)], first | second, true),
            first
        );
        assert_eq!(
            largest_cache_mask(&[(32, second), (32, first)], first | second, false),
            first | second
        );
    }

    #[test]
    fn symmetric_l3_domains_smaller_than_console_keep_union() {
        let first = 0x0fff;
        let second = 0x0fff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (32, second)], first | second, true),
            first | second
        );
    }

    #[test]
    fn symmetric_l3_tie_uses_console_processor_threshold() {
        let fourteen = (1u64 << CONSOLE_PROCESSORS) - 1;
        let second_fourteen = fourteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_fourteen), (32, fourteen)],
                fourteen | second_fourteen,
                true
            ),
            fourteen
        );
        let thirteen = (1u64 << (CONSOLE_PROCESSORS - 1)) - 1;
        let second_thirteen = thirteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_thirteen), (32, thirteen)],
                thirteen | second_thirteen,
                true
            ),
            thirteen | second_thirteen
        );
    }
}
