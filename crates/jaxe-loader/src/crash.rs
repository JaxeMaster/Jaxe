//! Names the faulting code when title code crashes.
//!
//! A vectored handler sees every exception first, so it only prints the
//! kinds that end a process (access violations and the like, and
//! breakpoints: titles assert with `int3`, fatal without a debugger) as
//! first-chance, since a handler may still take them (ntdll's loader does
//! with its own probes). What nobody handles, of any kind (an uncaught C++
//! exception too), is reported from the unhandled-exception filter
//! (`report_unhandled`, which the runtime calls ahead of the title's own)
//! and appended to the crash log, with the title's last debug output, which
//! often states the reason. Panics of ours go to the crash log too.

use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::{
    EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT, EXCEPTION_ILLEGAL_INSTRUCTION, EXCEPTION_IN_PAGE_ERROR,
    EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION, EXCEPTION_STACK_OVERFLOW, HMODULE,
};

use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, M128A, RtlLookupFunctionEntry,
    RtlVirtualUnwind, SetUnhandledExceptionFilter, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Frames listed per report.
pub(crate) const MAX_FRAMES: usize = 40;

/// The file crash reports are appended to, besides being printed.
static LOG: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Also appends every unhandled-exception report and panic to `file`, so a
/// crash can be read after the console is gone.
pub fn log_crashes_to(file: std::path::PathBuf) {
    if LOG.set(file).is_ok() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            append_to_log(&format!(
                "jaxe: panic on thread {:?}: {info}\n{}",
                std::thread::current().name().unwrap_or("?"),
                title_output()
            ));
        }));
    }
}

/// Prints to stderr. `eprint!` panics when that fails (the disk is full, the
/// device is gone, memory ran out), and a panic in an exception handler ends
/// the process with the first failure unsaid.
fn say(text: &str) {
    use std::io::Write;
    let _ = std::io::stderr().write_all(text.as_bytes());
}

/// Appends a failure that is not an exception (the host GPU's) to the crash
/// log, with the title's last debug output, and prints it.
pub fn log_crash(text: &str) {
    let text = format!(
        "{text}
{}",
        title_output()
    );
    say(&text);
    append_to_log(&text);
}

fn append_to_log(text: &str) {
    use std::io::Write;
    let Some(file) = LOG.get() else { return };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let opened = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file);
    if let Ok(mut f) = opened {
        let _ = write!(
            f,
            "unix time {now}, process {}\n{text}\n",
            std::process::id()
        );
    }
}

/// The title's last lines of debug output, kept for crash reports.
static SAID: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const SAID_LINES: usize = 8;

/// Keeps a line of the title's debug output for the next crash report.
pub fn note_title_output(line: &str) {
    if line.is_empty() {
        return;
    }
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() == SAID_LINES {
        said.pop_front();
    }
    said.push_back(line.to_owned());
}

/// The kept lines, one per report line; nothing if another thread holds
/// them (it may be the one that faulted).
fn title_output() -> String {
    let Ok(said) = SAID.try_lock() else {
        return String::new();
    };
    said.iter()
        .map(|l| format!("  title said: {l}\n"))
        .collect()
}

/// Installs the handlers; call once before running title code.
pub fn report_crashes() -> anyhow::Result<()> {
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        unsafe { report_unhandled(info) };
        EXCEPTION_CONTINUE_SEARCH
    }
    // SAFETY: registers handlers that only read the exception they are
    // given; the title's own filter, once it sets one, takes the place of
    // ours and calls `report_unhandled` first.
    // The console instruction setting read here, not first in the handler (which must not take locks).
    crate::console_insn::read_settings();
    unsafe {
        let handler = AddVectoredExceptionHandler(0, Some(handler));
        anyhow::ensure!(
            !handler.is_null() || !crate::console_insn::legacy::selected(),
            "cannot install the Windows handler required for legacy AVX compatibility"
        );
        SetUnhandledExceptionFilter(Some(filter));
    }
    #[cfg(feature = "diagnostics")]
    crate::tls_watch::install();
    Ok(())
}

/// What the vectored handler reports as it happens.
const FATAL: [i32; 6] = [
    EXCEPTION_ACCESS_VIOLATION,
    EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_PRIV_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO,
    EXCEPTION_STACK_OVERFLOW,
    EXCEPTION_BREAKPOINT,
];

/// Faulting places that are given a full first-chance report only a few times.
const REPORT_SITES: usize = 32;
/// Full reports each place gets as it happens; after them only a line at each power of ten.
const FULL_REPORTS: u32 = 3;

/// How often each fault was seen ([`fault_key`]: the same kind at the same instruction, touching the same address).
/// A mod that probes memory under a handler of its own (a mod menu scanning the title's pools with guarded reads)
/// can fault hundreds of times in a row, and the handler that takes each one is not ours; a full report is some 35
/// lines, each its own write, on the thread that faulted.
struct Repeats {
    at: [AtomicUsize; REPORT_SITES],
    seen: [AtomicU32; REPORT_SITES],
}

/// What to print of a first-chance exception.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Full,
    /// Only the count, which has just reached this number.
    Count(u32),
    Nothing,
}

impl Repeats {
    const fn new() -> Self {
        Repeats {
            at: [const { AtomicUsize::new(0) }; REPORT_SITES],
            seen: [const { AtomicU32::new(0) }; REPORT_SITES],
        }
    }

    /// Counts a fault of key `at` ([`fault_key`], never 0: 0 marks a free place) (no lock, no allocation: the
    /// handler runs on any thread, in any state). A full table reports everything in full, as before.
    fn note(&self, at: usize) -> Verdict {
        if at == 0 {
            return Verdict::Full;
        }
        for i in 0..REPORT_SITES {
            let mut have = self.at[i].load(Relaxed);
            if have == 0 {
                have = self.at[i]
                    .compare_exchange(0, at, Relaxed, Relaxed)
                    .map_or_else(|other| other, |_| at);
            }
            if have == at {
                let n = self.seen[i].fetch_add(1, Relaxed).saturating_add(1);
                return if n <= FULL_REPORTS {
                    Verdict::Full
                } else if n >= 10 && is_power_of_ten(n) {
                    Verdict::Count(n)
                } else {
                    Verdict::Nothing
                };
            }
        }
        Verdict::Full
    }
}

/// What makes two faults the same one for [`Repeats`]: the exception's code, the instruction, and of an access
/// violation the address it touched (`data`; 0 of any other). The instruction alone is not enough: a mod's guarded
/// probe and a fault of the title's own at the same instruction, on another pointer, are different news, and the
/// second must not come out as a count of the first. Never 0, and a call through a null pointer (instruction 0) has
/// a key like any other.
fn fault_key(code: i32, at: usize, data: usize) -> usize {
    let mut key = at as u64;
    key = key.rotate_left(21) ^ u64::from(code as u32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    key = key.rotate_left(21) ^ (data as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    (key | 1) as usize
}

fn is_power_of_ten(mut n: u32) -> bool {
    while n >= 10 && n.is_multiple_of(10) {
        n /= 10;
    }
    n == 1
}

static REPEATS: Repeats = Repeats::new();

/// Console CPUs are Zen 2: titles use AMD-only instructions Intel CPUs
/// lack. Does their job instead: `clzero` (`0f 01 fc`) zeroes the 64-byte
/// line at `rax`; `monitorx`/`mwaitx` (`0f 01 fa`/`fb`) are wait hints, so
/// a spin loop around them works with mwaitx as a yield.
unsafe fn emulate_amd_only(info: *mut EXCEPTION_POINTERS) -> bool {
    // SAFETY: the system passes valid exception pointers; the faulting
    // instruction's bytes are readable, as the CPU just fetched them.
    unsafe {
        let record = &*(*info).ExceptionRecord;
        let context = &mut *(*info).ContextRecord;
        if record.ExceptionCode != EXCEPTION_ILLEGAL_INSTRUCTION {
            return false;
        }
        let code = context.Rip as *const u8;
        match code.cast::<[u8; 3]>().read_unaligned() {
            [0x0f, 0x01, 0xfc] => ((context.Rax & !63) as *mut u8).write_bytes(0, 64),
            [0x0f, 0x01, 0xfa] => {}
            [0x0f, 0x01, 0xfb] => std::thread::yield_now(),
            _ => {
                // Only bytes inside the faulting instruction's page are read: the next page may
                // not be mapped.
                let room = 0x1000 - (context.Rip as usize & 0xfff);
                let mut bytes = [0u8; 32];
                let n = room.min(bytes.len());
                std::ptr::copy_nonoverlapping(code, bytes.as_mut_ptr(), n);
                if let Some(pass) = clwb_loop(&bytes[..n]) {
                    // A whole write-back loop in one exception (see `clwb_loop`).
                    let limit = *gpr(context, pass.limit);
                    let base = gpr(context, pass.base);
                    *base = if *base <= limit {
                        base.wrapping_add(((limit - *base) / 64 + 1) * 64)
                    } else {
                        base.wrapping_add(64)
                    };
                    let flags = cmp_flags(*base, limit);
                    context.EFlags = context.EFlags & !CMP_FLAGS | flags;
                    context.Rip += pass.len as u64;
                    return true;
                }
                if n >= 15
                    && let Some(len) = clwb_len(bytes[..15].try_into().unwrap_or([0; 15]))
                {
                    // A write-back hint: the PC's memory is coherent, so it has nothing to do.
                    context.Rip += len as u64;
                    return true;
                }
                let Some(len) = sse4a(code, &mut context.Anonymous.FltSave.XmmRegisters) else {
                    return false;
                };
                context.Rip += len as u64;
                return true;
            }
        }
        context.Rip += 3;
    }
    true
}

/// `clwb m8` (`66 [rex] 0f ae /6`, a memory operand), which Intel CPUs before
/// Ice Lake lack: its length, or `None` for any other instruction.
fn clwb_len(code: [u8; 15]) -> Option<usize> {
    let at = if code[1] & 0xf0 == 0x40 { 2 } else { 1 };
    if code[0] != 0x66 || code[at] != 0x0f || code[at + 1] != 0xae {
        return None;
    }
    let modrm = code[at + 2];
    let (mode, rm) = (modrm >> 6, modrm & 7);
    if mode == 3 || (modrm >> 3) & 7 != 6 {
        return None;
    }
    let mut len = at + 3;
    let mut base = rm;
    if rm == 4 {
        base = code[len] & 7;
        len += 1;
    }
    len += match mode {
        0 if rm == 5 || (rm == 4 && base == 5) => 4,
        1 => 1,
        2 => 4,
        _ => 0,
    };
    Some(len)
}

/// A `clwb` write-back loop as the title's compilers build it, one cache line a
/// pass (`base` and `limit` any registers):
///
/// ```text
/// top: clwb [base]
///      add  base, 0x40
///      cmp  base, limit
///      jbe  top
/// ```
///
/// An exception costs about a microsecond and the title writes back whole
/// buffers this way while it loads, so the loop is done in one: `clwb` has
/// nothing to do on the PC, `base` ends past `limit` as the last pass leaves it.
struct ClwbLoop {
    base: u8,
    limit: u8,
    /// Bytes from `clwb` to the instruction after `jbe`.
    len: usize,
}

fn clwb_loop(code: &[u8]) -> Option<ClwbLoop> {
    // clwb [base]: 66 [40|41] 0f ae, ModRM mod 00, reg 6, no SIB or displacement.
    let (rex, at) = match code.get(1)? {
        0x40 | 0x41 => (code[1], 2),
        _ => (0, 1),
    };
    if *code.first()? != 0x66 || code.get(at..at + 2)? != [0x0f, 0xae] {
        return None;
    }
    let modrm = *code.get(at + 2)?;
    let rm = modrm & 7;
    if modrm >> 6 != 0 || (modrm >> 3) & 7 != 6 || rm == 4 || rm == 5 {
        return None;
    }
    let base = rm | (rex & 1) << 3;
    // add base, 0x40: REX.W(+B) 83 /0 ib.
    let add = at + 3;
    if *code.get(add..add + 4)? != [0x48 | base >> 3, 0x83, 0xc0 | (base & 7), 0x40] {
        return None;
    }
    // cmp base, limit: REX.W 39 /r with base in r/m.
    let cmp = add + 4;
    let &[cmp_rex @ 0x48..=0x4f, 0x39, cmp_modrm] = code.get(cmp..cmp + 3)? else {
        return None;
    };
    if cmp_modrm >> 6 != 3 || (cmp_modrm & 7 | (cmp_rex & 1) << 3) != base {
        return None;
    }
    let limit = (cmp_modrm >> 3) & 7 | (cmp_rex & 4) << 1;
    // jbe top.
    let jump = cmp + 3;
    let len = jump + 2;
    if *code.get(jump)? != 0x76 || i64::from(*code.get(jump + 1)? as i8) != -(len as i64) {
        return None;
    }
    (limit != base).then_some(ClwbLoop { base, limit, len })
}

/// The general register numbered `n` as instructions encode it.
fn gpr(context: &mut CONTEXT, n: u8) -> &mut u64 {
    match n & 15 {
        0 => &mut context.Rax,
        1 => &mut context.Rcx,
        2 => &mut context.Rdx,
        3 => &mut context.Rbx,
        4 => &mut context.Rsp,
        5 => &mut context.Rbp,
        6 => &mut context.Rsi,
        7 => &mut context.Rdi,
        8 => &mut context.R8,
        9 => &mut context.R9,
        10 => &mut context.R10,
        11 => &mut context.R11,
        12 => &mut context.R12,
        13 => &mut context.R13,
        14 => &mut context.R14,
        _ => &mut context.R15,
    }
}

/// The status flags `cmp a, b` leaves (CF, PF, AF, ZF, SF, OF) as `EFLAGS` bits.
fn cmp_flags(a: u64, b: u64) -> u32 {
    let r = a.wrapping_sub(b);
    u32::from(a < b)
        | u32::from((r as u8).count_ones().is_multiple_of(2)) << 2
        | (((a ^ b ^ r) >> 4) as u32 & 1) << 4
        | u32::from(r == 0) << 6
        | ((r >> 63) as u32) << 7
        | ((((a ^ b) & (a ^ r)) >> 63) as u32) << 11
}
const CMP_FLAGS: u32 = 0x8d5;

/// SSE4a's `extrq`/`insertq` (register forms, the only ones there are) on
/// the saved XMM registers; returns the instruction's length.
unsafe fn sse4a(code: *const u8, xmm: &mut [M128A; 16]) -> Option<usize> {
    // SAFETY: the caller's code bytes are readable up to the instruction's end.
    let b = |i: usize| unsafe { code.add(i).read() };
    let prefix = b(0);
    let (rex, at) = if b(1) & 0xf0 == 0x40 {
        (b(1), 2)
    } else {
        (0, 1)
    };
    if !matches!(prefix, 0x66 | 0xf2) || b(at) != 0x0f || !matches!(b(at + 1), 0x78 | 0x79) {
        return None;
    }
    let modrm = b(at + 2);
    if modrm >> 6 != 3 {
        return None;
    }
    let dst = usize::from((modrm >> 3) & 7 | (rex & 4) << 1);
    let src = usize::from(modrm & 7 | (rex & 1) << 3);
    let immediate = b(at + 1) == 0x78;
    let (fields, len) = if immediate {
        ((b(at + 3), b(at + 4)), at + 5)
    } else {
        // extrq reads its fields from src's low half, insertq from its high.
        let f = if prefix == 0x66 {
            xmm[src].Low
        } else {
            xmm[src].High as u64
        };
        ((f as u8, (f >> 8) as u8), at + 3)
    };
    let (n, at_bit) = (u32::from(fields.0 & 63), u32::from(fields.1 & 63));
    let bits = if n == 0 { 64 } else { n };
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    if prefix == 0x66 {
        // extrq: register form takes its fields from src, works on dst.
        if immediate && (modrm >> 3) & 7 != 0 {
            return None;
        }
        let target = if immediate { src } else { dst };
        xmm[target].Low = (xmm[target].Low >> at_bit) & mask;
    } else {
        let value = (xmm[src].Low & mask) << at_bit;
        xmm[dst].Low = xmm[dst].Low & !(mask << at_bit) | value;
    }
    Some(len)
}

pub(crate) unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the system passes a valid EXCEPTION_POINTERS structure.
    let pointers = unsafe { &*info };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    // an instruction of the console's CPU this one lacks: emulated, the title goes on
    // SAFETY: the system passed a non-null exception record above.
    let fault = unsafe { &*pointers.ExceptionRecord };
    if fault.ExceptionCode == EXCEPTION_ILLEGAL_INSTRUCTION {
        // SAFETY: the faulting thread's context and its exception record.
        let r = unsafe { crate::console_insn::emulate(&mut *pointers.ContextRecord, fault) };
        if r != 0 {
            return r;
        }
    }
    // SAFETY: the system passes valid exception pointers.
    if unsafe { emulate_amd_only(info) } {
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    // SAFETY: as above.
    // SAFETY: as above.
    let (code, at, data) = unsafe {
        let record = &*(*info).ExceptionRecord;
        // (an access violation's second parameter is the address it read, wrote or ran)
        let data =
            if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION && record.NumberParameters >= 2 {
                record.ExceptionInformation[1]
            } else {
                0
            };
        (record.ExceptionCode, record.ExceptionAddress as usize, data)
    };
    if FATAL.contains(&code) {
        match REPEATS.note(fault_key(code, at, data)) {
            // SAFETY: as above.
            Verdict::Full => unsafe { report("first-chance exception", info, false) },
            Verdict::Count(n) => say(&format!(
                "jaxe: first-chance exception {:#010x} at {} again: {n} times so far (the full report is said {FULL_REPORTS} times for one fault at one place)\n",
                code as u32,
                locate(at)
            )),
            Verdict::Nothing => {}
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// For an unhandled-exception filter: reports the exception that is about
/// to end the process, and appends it to the crash log.
///
/// # Safety
/// `info` comes from the system, for an exception being dispatched.
pub unsafe fn report_unhandled(info: *const EXCEPTION_POINTERS) {
    // SAFETY: forwarded from the caller.
    unsafe { say_first(info) };
    capture_dump("crash", info);
    // SAFETY: forwarded from the caller.
    unsafe { report("unhandled exception", info, true) };
}

/// Says where the process ends before anything else, without the heap: when
/// that is damaged, the dump and the report below fault themselves, and the
/// first fault was never said. The launcher looks for the report's own words,
/// so this line has others.
///
/// # Safety
/// See [`report_unhandled`].
unsafe fn say_first(info: *const EXCEPTION_POINTERS) {
    use std::io::Write;
    // SAFETY: null or valid, from the system.
    let Some(record) = (unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) }) else {
        return;
    };
    // SAFETY: asks for the program's own base.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let mut line = [0u8; 160];
    let mut rest = &mut line[..];
    let _ = writeln!(
        rest,
        "jaxe: ending on {:#010x} at address {:#x}, data {:#x}, jaxe.exe at {base:#x}",
        record.ExceptionCode as u32,
        record.ExceptionAddress as usize,
        record.ExceptionInformation[1],
    );
    let left = rest.len();
    let _ = std::io::stderr().write_all(&line[..line.len() - left]);
}

/// Called by the watchdog once on entry to a sustained stall.
pub fn hang_dump() {
    capture_dump("hang", std::ptr::null());
}

fn capture_dump(kind: &'static str, exception: *const EXCEPTION_POINTERS) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WRITING: AtomicBool = AtomicBool::new(false);
    let Some(log) = LOG.get() else { return };
    if std::env::var_os("JAXE_MINIDUMPS").is_some_and(|s| s == "0")
        || WRITING.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let dir = log.with_file_name("jaxe-dumps");
    if let Err(error) = write_dump(&dir, kind, exception) {
        append_to_log(&format!("minidump failed: {error}\n"));
    }
    WRITING.store(false, Ordering::Release);
}

fn write_dump(
    dir: &std::path::Path,
    kind: &str,
    exception: *const EXCEPTION_POINTERS,
) -> std::io::Result<()> {
    use std::{fs, os::windows::io::AsRawHandle};
    use windows_sys::Win32::System::{Diagnostics::Debug::*, Threading::*};
    fs::create_dir_all(dir)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let path = dir.join(format!(
        "jaxe-{}-{}-{kind}.dmp",
        now.as_nanos(),
        std::process::id()
    ));
    let file = fs::File::create_new(&path)?;
    // SAFETY: the filter's exception record remains live during this synchronous call.
    // The hang path has no exception. The process and file handles are valid here.
    let ok = unsafe {
        let info = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: GetCurrentThreadId(),
            ExceptionPointers: exception.cast_mut(),
            ClientPointers: 0,
        };
        MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            file.as_raw_handle(),
            MiniDumpWithThreadInfo | MiniDumpIgnoreInaccessibleMemory,
            if exception.is_null() {
                std::ptr::null()
            } else {
                &info
            },
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        drop(file);
        let _ = fs::remove_file(path);
        return Err(err);
    }
    drop(file);
    let mut dumps: Vec<_> = fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let body = name.to_str()?.strip_prefix("jaxe-")?.strip_suffix(".dmp")?;
            let mut fields = body.split('-');
            let timestamp = fields.next()?.parse::<u128>().ok()?;
            fields.next()?.parse::<u32>().ok()?;
            if !matches!(fields.next(), Some("hang" | "crash")) || fields.next().is_some() {
                return None;
            }
            Some((timestamp, entry.path()))
        })
        .collect();
    dumps.sort_unstable();
    for (_, old) in dumps.iter().rev().skip(3) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

#[test]
fn watchdog_dump_contains_minidump_header() {
    let dir = std::env::temp_dir().join(format!("jaxe-dump-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let foreign = dir.join("jaxe-other.dmp");
    std::fs::write(&foreign, []).unwrap();
    for i in 1..=3 {
        std::fs::write(dir.join(format!("jaxe-{i}-1-hang.dmp")), []).unwrap();
    }
    write_dump(&dir, "hang", std::ptr::null()).unwrap();
    assert!(foreign.exists());
    assert!(!dir.join("jaxe-1-1-hang.dmp").exists());
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| std::fs::read(e.path()).unwrap().starts_with(b"MDMP"))
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// The bytes at `at` as hex, as many as the longest x86 instruction (15),
/// but none past the end of `at`'s page: the next page may not be mapped.
/// For an instruction the CPU refused, they name it (`0f 01 fd` is
/// `rdpru`), which the address alone does not.
///
/// # Safety
/// `at`'s page is readable.
unsafe fn instruction_bytes(at: usize) -> String {
    let n = (0x1000 - (at & 0xfff)).min(15);
    // SAFETY: `n` bytes from `at` stay inside its page, which the caller
    // says is readable.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, n) };
    let hex: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(" ")
}

/// MSVC's code for a C++ `throw`, and its magic first parameter.
const CPP_EXCEPTION: i32 = 0xE06D_7363_u32 as i32;
const CPP_MAGIC: usize = 0x1993_0520;

/// What a C++ throw threw: the decorated name of its type, then its value
/// where that names the cause (an integer, e.g. an HRESULT; a standard
/// exception's message).
///
/// # Safety
/// `p` are the parameters of a live MSVC throw (`p[0]` the magic).
unsafe fn thrown(p: &[usize]) -> Option<String> {
    if p.len() < 4 || p[0] != CPP_MAGIC || p[2] == 0 || p[3] == 0 {
        return None;
    }

    // A corrupted count must not make the crash handler walk an unbounded
    // array while the process is already failing.
    const MAX_CATCHABLE_TYPES: usize = 64;
    let rva = |at: usize| -> Option<usize> {
        if at == 0 {
            return None;
        }
        let value = unsafe { (at as *const u32).read_unaligned() } as usize;
        (value != 0).then_some(value)
    };

    // SAFETY: for a live MSVC throw, ThrowInfo + 12 holds the catchable-type
    // array RVA relative to the image base in p[3].
    let types = p[3].checked_add(rva(p[2].checked_add(12)?)?)?;
    let count = unsafe { (types as *const u32).read_unaligned() } as usize;
    if count == 0 || count > MAX_CATCHABLE_TYPES {
        return None;
    }

    let name = |i: usize| -> Option<String> {
        let entry = types.checked_add(4usize.checked_add(i.checked_mul(4)?)?)?;
        let catchable = p[3].checked_add(rva(entry)?)?;
        let descriptor = p[3].checked_add(rva(catchable.checked_add(4)?)?)?;
        let at = descriptor.checked_add(16)?;
        // SAFETY: a live catchable type points to its TypeDescriptor; the
        // decorated name begins after the two pointer-sized header fields.
        Some(unsafe {
            std::ffi::CStr::from_ptr(at as *const std::ffi::c_char)
                .to_string_lossy()
                .into_owned()
        })
    };

    // Do not read the first entry until the array's count has been checked.
    let first = name(0)?;
    let value = match first.as_str() {
        // int, unsigned, long (HRESULT), unsigned long
        ".H" | ".I" | ".J" | ".K" if p[1] != 0 => {
            let value = unsafe { (p[1] as *const u32).read_unaligned() };
            format!(" = {value:#010x}")
        }
        // std::exception keeps its message after the table pointer.
        _ if (0..count).any(|i| name(i).as_deref() == Some(".?AVexception@std@@")) => {
            if p[1] == 0 {
                String::new()
            } else {
                let at = p[1].checked_add(std::mem::size_of::<usize>())?;
                // SAFETY: the object is a live std::exception; its message
                // pointer follows the vtable pointer.
                let message = unsafe { (at as *const *const std::ffi::c_char).read_unaligned() };
                if message.is_null() {
                    String::new()
                } else {
                    format!(": {}", unsafe {
                        std::ffi::CStr::from_ptr(message).to_string_lossy()
                    })
                }
            }
        }
        _ => String::new(),
    };
    Some(format!("{first}{value}"))
}

fn in_page_detail(
    record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
) -> String {
    if record.NumberParameters < 3 {
        return " (in-page I/O status unavailable)".into();
    }
    let p = &record.ExceptionInformation;
    let kind = match p[0] {
        0 => "read",
        1 => "write",
        8 => "execute",
        _ => "access",
    };
    format!(" ({kind} {:#x}, I/O status {:#010x})", p[1], p[2] as u32)
}

fn access_violation_detail(
    record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
) -> String {
    if record.NumberParameters < 2 {
        return format!(
            " (access violation details unavailable: {} exception parameter(s))",
            record.NumberParameters
        );
    }

    let p = record.ExceptionInformation;
    let kind = match p[0] {
        0 => "read",
        1 => "write",
        _ => "execute",
    };
    format!(" ({kind} {:#x}: {})", p[1], memory_at(p[1]))
}

// These register meanings are specific to this title image and instruction.
// Avoid dereferencing title memory from the exception filter.
fn title_breakpoint(location: &str, context: &CONTEXT) -> Option<String> {
    let offset = location.strip_prefix("jaxe-image-b99f876b74d4a77f.dll+")?;
    match offset {
        "0x4dcbc9d" if (context.Rbx as u32) < context.Rsi as u32 => Some(format!(
            "title: buffer append exceeds remaining capacity (requested_bytes={}, remaining_bytes={})",
            context.Rsi as u32, context.Rbx as u32
        )),
        "0x4da6315" if context.R9 == 0 => Some("title: empty address range table".into()),
        "0x4da6315" if context.R9 == context.Rax && context.R9 <= 510 => Some(format!(
            "title: address outside all ranges (ranges_checked={})",
            context.R9
        )),
        _ => None,
    }
}

// A watchdog callback can write to zero to terminate the title. Require
// the exact caller too, since the same callback can run for other reasons.
fn title_watchdog(
    record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
    site: &str,
    caller: &str,
) -> bool {
    const IMAGE: &str = "jaxe-image-b99f876b74d4a77f.dll+";
    record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
        && record.NumberParameters >= 2
        && record.ExceptionInformation[..2] == [1, 0]
        && matches!(
            (site.strip_prefix(IMAGE), caller.strip_prefix(IMAGE)),
            (Some("0x23cf683" | "0x29e0880"), Some("0x2215c35"))
                | (Some("0x2215c35"), Some("0x2215eca"))
        )
}

/// # Safety
/// See [`report_unhandled`].
unsafe fn report(what: &str, info: *const EXCEPTION_POINTERS, to_file: bool) {
    if info.is_null() {
        let text = format!("jaxe: {what}: null exception pointers\n");
        say(&text);
        if to_file {
            append_to_log(&text);
        }
        return;
    }
    // SAFETY: the system passes a valid EXCEPTION_POINTERS structure.
    let pointers = unsafe { &*info };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        let text = format!("jaxe: {what}: exception record or context is null\n");
        say(&text);
        if to_file {
            append_to_log(&text);
        }
        return;
    }
    // SAFETY: both pointers were checked above and come from the system.
    let (record, context) = unsafe { (&*pointers.ExceptionRecord, &*pointers.ContextRecord) };
    let code = record.ExceptionCode;
    let at = record.ExceptionAddress as usize;
    let p = record.ExceptionInformation;
    let detail = if code == EXCEPTION_ACCESS_VIOLATION {
        access_violation_detail(record)
    } else if code == EXCEPTION_IN_PAGE_ERROR {
        in_page_detail(record)
    } else if code == CPP_EXCEPTION && record.NumberParameters >= 4 && p[0] == CPP_MAGIC {
        // SAFETY: the exception record has the four parameters required for an MSVC throw.
        match unsafe { thrown(&p) } {
            Some(thrown) => format!(" (C++ {thrown} thrown)"),
            None => " (C++ exception metadata unavailable)".into(),
        }
    } else if code == EXCEPTION_ILLEGAL_INSTRUCTION || code == EXCEPTION_PRIV_INSTRUCTION {
        // SAFETY: the CPU refused the instruction at `at`, so it fetched it.
        format!(" (code {})", unsafe { instruction_bytes(at) })
    } else {
        String::new()
    };
    // Printed line by line (a fault while unwinding must not lose the
    // lines before it), and kept for the file.
    let mut text = String::new();
    let mut line = |l: String| {
        say(&format!("{l}\n"));
        text.push_str(&l);
        text.push('\n');
    };
    let location = locate(at);
    line(format!(
        "jaxe: {what} {:#010x} at {location}{detail}",
        code as u32
    ));
    if code == EXCEPTION_STACK_OVERFLOW {
        // SAFETY: both outputs are writable and the filter runs on the faulting thread.
        let (mut low, mut high) = (0, 0);
        let tid = unsafe {
            GetCurrentThreadStackLimits(&mut low, &mut high);
            windows_sys::Win32::System::Threading::GetCurrentThreadId()
        };
        line(format!(
            "  stack overflow on thread {tid}, stack limits {low:#x}..{high:#x}"
        ));
    }
    if to_file
        && code == EXCEPTION_BREAKPOINT
        && let Some(reason) = title_breakpoint(&location, context)
    {
        line(reason);
    }
    line(format!(
        "  rax {:#x} rbx {:#x} rcx {:#x} rdx {:#x} rsi {:#x} rdi {:#x} rsp {:#x} rbp {:#x}",
        context.Rax,
        context.Rbx,
        context.Rcx,
        context.Rdx,
        context.Rsi,
        context.Rdi,
        context.Rsp,
        context.Rbp
    ));
    line(format!(
        "  r8 {:#x} r9 {:#x} r10 {:#x} r11 {:#x} r12 {:#x} r13 {:#x} r14 {:#x} r15 {:#x}",
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15
    ));
    let mut watchdog = false;
    for (i, pc) in unwind(*context).into_iter().enumerate() {
        let frame = locate(pc as usize);
        line(format!("  #{i:<2} {frame}"));
        if to_file && i == 1 && context.Rip == at as u64 {
            watchdog = title_watchdog(record, &location, &frame);
        }
    }
    if watchdog {
        line("title: watchdog termination. Check for an earlier stall report.".into());
    }
    // A breakpoint is a title assertion. One of them fires on a pointer
    // read from the thread's static block (the texture-request job's lists
    // at +0x188 to +0x1C8): the words
    // there say how wide the write that spoiled it was.
    if code as u32 == 0x8000_0003 {
        if let Some(index) = crate::tls::title_tls_index() {
            let array: usize;
            // SAFETY: the thread's TLS array pointer, a plain load.
            unsafe {
                std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags))
            };
            // SAFETY: the array has the title's slot; its block, if the
            // thread has one, is larger than the words read.
            let block = if array == 0 {
                0
            } else {
                unsafe { ((array + index as usize * 8) as *const usize).read() }
            };
            if block != 0 {
                // SAFETY: as above.
                let words: Vec<String> = (0x180..0x1D0)
                    .step_by(8)
                    .map(|at| format!("{:#x}", unsafe { ((block + at) as *const u64).read() }))
                    .collect();
                line(format!(
                    "  the title's thread-local block at {block:#x}, +0x180 to +0x1c8: {}",
                    words.join(" ")
                ));
                #[cfg(feature = "diagnostics")]
                line(crate::tls_watch::at_assertion(block));
            }
        }
    }
    if to_file {
        let said = title_output();
        say(&said);
        text.push_str(&said);
        append_to_log(&text);
    }
}

/// Return addresses of the faulting thread's frames, from the faulting
/// instruction up, by the unwind data of each image (the Windows loader
/// registered it for title images too). Code without unwind data (our
/// thunks, leaf functions) is taken to have its return address at `rsp`.
pub(crate) fn unwind(context: CONTEXT) -> Vec<u64> {
    let (mut low, mut high) = (0, 0);
    // SAFETY: writes the current thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    unwind_into(context, low, high, &mut frames);
    frames
}

/// A `CONTEXT` at the 16-byte alignment the unwind and capture functions need.
#[repr(C, align(16))]
pub(crate) struct Aligned16(pub(crate) CONTEXT);

/// [`unwind`] for any thread of the process, its stack being `low..high`;
/// pushes no more than `MAX_FRAMES`, so it does not allocate when `frames`
/// has that capacity (another thread may be suspended holding the heap).
pub(crate) fn unwind_into(context: CONTEXT, low: usize, high: usize, frames: &mut Vec<u64>) {
    // `RtlVirtualUnwind` writes the context with 16-byte aligned stores, and
    // windows-sys declares `CONTEXT` without that alignment: a by-value copy on
    // the stack can land 8 bytes off and fault (seen in a debug build).
    let mut aligned = Aligned16(context);
    let context = &mut aligned.0;
    frames.push(context.Rip);
    while frames.len() < MAX_FRAMES {
        // Stop where reading the stack would fault inside this handler.
        let rsp = context.Rsp as usize;
        if rsp < low || rsp + 8 > high {
            break;
        }
        let mut image = 0;
        // SAFETY: looks up the function table entry covering `Rip`, if any.
        let entry = unsafe { RtlLookupFunctionEntry(context.Rip, &mut image, null_mut()) };
        if entry.is_null() {
            // SAFETY: `rsp` is inside this thread's stack.
            context.Rip = unsafe { (rsp as *const u64).read() };
            context.Rsp += 8;
        } else {
            let (mut data, mut frame) = (null_mut(), 0);
            // SAFETY: `entry` belongs to `image`; the context is our copy.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image,
                    context.Rip,
                    entry,
                    context,
                    &mut data,
                    &mut frame,
                    null_mut(),
                )
            };
        }
        if context.Rip == 0 {
            break;
        }
        frames.push(context.Rip);
    }
}

/// `module+rva`, or the bare address.
pub fn locate(address: usize) -> String {
    module_of(address).unwrap_or_else(|| format!("{address:#x}"))
}

fn module_of(address: usize) -> Option<String> {
    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: looks up the module containing `address`; no reference taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return None;
    }
    let mut path = [0u16; 260];
    // SAFETY: `module` is a loaded module; the buffer length is passed.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = String::from_utf16_lossy(&path[..len as usize]);
    let name = path.rsplit('\\').next().unwrap_or(&path);
    Some(format!("{name}+{:#x}", address - module as usize))
}

/// What is at `address`, for an access violation there: nothing, memory
/// reserved but never committed, a guard page, or the protection the access
/// broke (with the module, for an image's pages). Each points at a different
/// cause: a wild pointer, an allocation whose commit failed, a stack
/// overrun, a write to code or constants.
fn memory_at(address: usize) -> String {
    use windows_sys::Win32::System::Memory::{
        MEM_FREE, MEM_IMAGE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE,
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
        PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };
    // SAFETY: a zeroed MEMORY_BASIC_INFORMATION is valid.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: reads the address space's bookkeeping, not `address` itself.
    let n = unsafe { VirtualQuery(address as *const _, &mut info, size_of_val(&info)) };
    if n == 0 {
        // Above the process's address space: Windows reports a
        // non-canonical address as all ones.
        return "outside the address space".into();
    }
    let protect = match info.State {
        MEM_FREE => return "nothing mapped there".into(),
        MEM_RESERVE => return "reserved, never committed".into(),
        _ if info.Protect & PAGE_GUARD != 0 => return "a guard page".into(),
        _ => match info.Protect & 0xff {
            PAGE_NOACCESS => "no access".into(),
            PAGE_READONLY => "read-only".into(),
            PAGE_READWRITE => "read-write".into(),
            PAGE_WRITECOPY => "copy-on-write".into(),
            PAGE_EXECUTE => "execute-only".into(),
            PAGE_EXECUTE_READ => "read-execute".into(),
            PAGE_EXECUTE_READWRITE => "read-write-execute".into(),
            PAGE_EXECUTE_WRITECOPY => "copy-on-write, executable".into(),
            _ => format!("protection {:#x}", info.Protect),
        },
    };
    match module_of(address) {
        Some(module) if info.Type == MEM_IMAGE => format!("{protect}, in {module}"),
        _ => protect,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run by itself, with a stderr that refuses every write: `eprint!` there
    /// ends the test process, `say` does not.
    #[test]
    fn a_refused_stderr_does_not_panic() {
        const INNER: &str = "JAXE_TEST_REFUSED_STDERR";
        if std::env::var_os(INNER).is_some() {
            assert!(std::panic::catch_unwind(|| eprint!("x")).is_err());
            say("x");
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let read_only = std::fs::File::open(&exe).unwrap();
        let status = std::process::Command::new(&exe)
            .args(["a_refused_stderr_does_not_panic", "--nocapture"])
            .env(INNER, "1")
            .stdout(std::process::Stdio::null())
            .stderr(read_only)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn repeated_first_chance_faults_are_reported_in_full_a_few_times() {
        let repeats = Repeats::new();
        let said: Vec<Verdict> = (0..1100).map(|_| repeats.note(0x1000)).collect();
        assert!(said[..3].iter().all(|v| *v == Verdict::Full));
        assert_eq!(said[3], Verdict::Nothing);
        let counts: Vec<u32> = said
            .iter()
            .filter_map(|v| {
                if let Verdict::Count(n) = v {
                    Some(*n)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(counts, [10, 100, 1000]);
        // Another place has its own count.
        assert_eq!(repeats.note(0x2000), Verdict::Full);
    }

    #[test]
    fn faults_that_differ_are_counted_apart() {
        let av = EXCEPTION_ACCESS_VIOLATION;
        // The same instruction: another address touched, or another kind of fault, is another fault.
        let probe = fault_key(av, 0x1_4043_7501, usize::MAX);
        assert_eq!(probe, fault_key(av, 0x1_4043_7501, usize::MAX));
        assert_ne!(probe, fault_key(av, 0x1_4043_7501, 0x10));
        assert_ne!(
            probe,
            fault_key(EXCEPTION_ILLEGAL_INSTRUCTION, 0x1_4043_7501, 0)
        );
        assert_ne!(probe, fault_key(av, 0x1_4043_7502, usize::MAX));
        // A call through a null pointer faults at instruction 0: a key like any other, never the free mark.
        assert_ne!(fault_key(av, 0, 0), 0);
        assert_ne!(fault_key(0, 0, 0), 0);
        let repeats = Repeats::new();
        for _ in 0..3 {
            assert_eq!(repeats.note(fault_key(av, 0, 0)), Verdict::Full);
        }
        assert_eq!(repeats.note(fault_key(av, 0, 0)), Verdict::Nothing);
        // ...and it takes no place from the next fault, which is still reported.
        assert_eq!(repeats.note(fault_key(av, 0x5000, 0x10)), Verdict::Full);
        // The free mark itself is never counted.
        for _ in 0..10 {
            assert_eq!(repeats.note(0), Verdict::Full);
        }
        // A mod's probe repeated, then the title's own fault at that instruction on another pointer: in full.
        for _ in 0..200 {
            repeats.note(probe);
        }
        assert_eq!(
            repeats.note(fault_key(av, 0x1_4043_7501, 0x28)),
            Verdict::Full
        );
    }

    #[test]
    fn a_full_table_reports_in_full() {
        let repeats = Repeats::new();
        for site in 1..=REPORT_SITES {
            assert_eq!(repeats.note(site * 16), Verdict::Full);
        }
        for _ in 0..10 {
            assert_eq!(repeats.note(0xdead_0000), Verdict::Full);
        }
    }

    #[repr(C, align(8))]
    struct ThrowStorage([u8; 128]);

    fn put_u32(storage: &mut ThrowStorage, offset: usize, value: u32) {
        // SAFETY: callers use offsets within the 128-byte test buffer.
        unsafe {
            storage
                .0
                .as_mut_ptr()
                .add(offset)
                .cast::<u32>()
                .write_unaligned(value);
        }
    }

    #[test]
    fn watchdog_requires_a_null_write_and_matching_caller_on_the_same_build() {
        // SAFETY: an empty C record contains no pointers we will follow.
        let mut record: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            unsafe { std::mem::zeroed() };
        record.ExceptionCode = EXCEPTION_ACCESS_VIOLATION;
        record.NumberParameters = 2;
        record.ExceptionInformation[0] = 1;
        let caller = "jaxe-image-b99f876b74d4a77f.dll+0x2215c35";
        let bootstrap = "jaxe-image-b99f876b74d4a77f.dll+0x2215eca";
        assert!(title_watchdog(&record, caller, bootstrap));
        for site in [
            "jaxe-image-b99f876b74d4a77f.dll+0x23cf683",
            "jaxe-image-b99f876b74d4a77f.dll+0x29e0880",
        ] {
            assert!(title_watchdog(&record, site, caller));
            assert!(!title_watchdog(&record, site, bootstrap));
            assert!(!title_watchdog(&record, site, ""));
            assert!(!title_watchdog(
                &record,
                &site.replace("b99f", "b99e"),
                caller
            ));
            assert!(!title_watchdog(
                &record,
                site,
                &caller.replace("b99f", "b99e")
            ));
        }
        record.ExceptionInformation[0] = 0;
        assert!(!title_watchdog(&record, caller, bootstrap));
        record.ExceptionInformation[0] = 1;
        record.ExceptionInformation[1] = 8;
        assert!(!title_watchdog(&record, caller, bootstrap));
        record.ExceptionInformation[1] = 0;
        record.NumberParameters = 1;
        assert!(!title_watchdog(&record, caller, bootstrap));
    }

    #[test]
    #[ignore = "sets the process-wide crash log, run alone"]
    fn overflow_report_records_the_faulting_thread_even_without_a_caller() {
        let path = std::env::temp_dir().join(format!("jaxe-overflow-{}.log", std::process::id()));
        assert!(!path.exists());
        log_crashes_to(path.clone());
        // SAFETY: empty C records. A zero stack pointer stops the unwind immediately.
        let (mut record, mut context): (
            windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
            CONTEXT,
        ) = unsafe { std::mem::zeroed() };
        record.ExceptionCode = EXCEPTION_STACK_OVERFLOW;
        let info = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: &mut context,
        };
        // SAFETY: pointers refer to the live records above. No inputs for the thread ID.
        let tid = unsafe {
            report("unhandled exception", &info, true);
            windows_sys::Win32::System::Threading::GetCurrentThreadId()
        };
        let report = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(report.contains(&format!("stack overflow on thread {tid}, stack limits 0x")));
        assert!(report.contains("#0 "));
        assert!(!report.contains("watchdog termination"));
    }

    #[test]
    fn title_breakpoints_distinguish_buffer_capacity_and_range_lookup() {
        let append = "jaxe-image-b99f876b74d4a77f.dll+0x4dcbc9d";
        let lookup = "jaxe-image-b99f876b74d4a77f.dll+0x4da6315";
        // SAFETY: integer register values only. No pointers are followed.
        let mut context: CONTEXT = unsafe { std::mem::zeroed() };
        context.Rbx = 64;
        context.Rsi = 72;
        assert!(
            title_breakpoint(append, &context)
                .unwrap()
                .contains("requested_bytes=72, remaining_bytes=64")
        );
        assert!(title_breakpoint(&append.replace("b99f", "b99e"), &context).is_none());
        context.Rsi = 64;
        assert!(title_breakpoint(append, &context).is_none());
        assert!(
            title_breakpoint(lookup, &context)
                .unwrap()
                .contains("empty")
        );
        context.R9 = 3;
        assert!(title_breakpoint(lookup, &context).is_none());
        context.Rax = 3;
        assert!(
            title_breakpoint(lookup, &context)
                .unwrap()
                .contains("ranges_checked=3")
        );
    }

    #[test]
    fn in_page_errors_preserve_the_io_status_without_reading_the_faulting_page() {
        // SAFETY: zero is a valid empty exception record.
        let mut r: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            unsafe { std::mem::zeroed() };
        r.ExceptionCode = EXCEPTION_IN_PAGE_ERROR;
        r.ExceptionInformation[..3].copy_from_slice(&[0, 0x1234, 0xc0000185u32 as i32 as usize]);
        r.NumberParameters = 2;
        assert_eq!(in_page_detail(&r), " (in-page I/O status unavailable)");
        r.NumberParameters = 3;
        assert_eq!(in_page_detail(&r), " (read 0x1234, I/O status 0xc0000185)");
    }

    #[test]
    fn access_violation_without_two_parameters_has_no_memory_detail() {
        let mut record: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            // SAFETY: EXCEPTION_RECORD is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };
        for count in [0, 1] {
            record.NumberParameters = count;
            assert_eq!(
                access_violation_detail(&record),
                format!(" (access violation details unavailable: {count} exception parameter(s))")
            );
        }
    }

    #[test]
    fn thrown_rejects_null_throw_metadata() {
        let parameters = [CPP_MAGIC, 0, 0, 0];
        assert_eq!(unsafe { thrown(&parameters) }, None);
    }

    #[test]
    fn thrown_rejects_empty_catchable_type_array() {
        let mut storage = ThrowStorage([0; 128]);
        let base = storage.0.as_mut_ptr() as usize;
        put_u32(&mut storage, 12, 32); // ThrowInfo::pCatchableTypeArray RVA.
        put_u32(&mut storage, 32, 0); // Empty catchable type array.
        let parameters = [CPP_MAGIC, 0, base, base];

        assert_eq!(unsafe { thrown(&parameters) }, None);
    }

    #[test]
    fn thrown_handles_null_std_exception_object() {
        let mut storage = ThrowStorage([0; 128]);
        let base = storage.0.as_mut_ptr() as usize;
        put_u32(&mut storage, 12, 32); // ThrowInfo::pCatchableTypeArray RVA.
        put_u32(&mut storage, 32, 1); // One catchable type.
        put_u32(&mut storage, 36, 48); // CatchableType RVA.
        put_u32(&mut storage, 52, 64); // TypeDescriptor RVA.
        let name = b".?AVexception@std@@\0";
        // SAFETY: the name and its NUL terminator fit in the test buffer.
        unsafe {
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                storage.0.as_mut_ptr().add(80),
                name.len(),
            );
        }
        let parameters = [CPP_MAGIC, 0, base, base];

        assert_eq!(
            unsafe { thrown(&parameters) },
            Some(".?AVexception@std@@".into())
        );
    }
}

#[cfg(test)]
mod handler_tests {
    use super::*;

    #[test]
    fn handler_ignores_null_exception_pointers() {
        assert_eq!(
            unsafe { handler(std::ptr::null_mut()) },
            EXCEPTION_CONTINUE_SEARCH
        );
    }
}

#[cfg(test)]
mod handler_record_tests {
    use super::*;

    #[test]
    fn handler_ignores_missing_record_or_context() {
        let mut record: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            // SAFETY: EXCEPTION_RECORD is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };
        let mut context: CONTEXT =
            // SAFETY: CONTEXT is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };

        let mut pointers = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: std::ptr::null_mut(),
        };
        assert_eq!(unsafe { handler(&mut pointers) }, EXCEPTION_CONTINUE_SEARCH);

        pointers.ExceptionRecord = std::ptr::null_mut();
        pointers.ContextRecord = &mut context;
        assert_eq!(unsafe { handler(&mut pointers) }, EXCEPTION_CONTINUE_SEARCH);
    }
}
