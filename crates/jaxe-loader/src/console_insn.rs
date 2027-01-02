//! Instructions of the console's processor that the host's may lack, done in
//! software.
//!
//! The title was compiled for the console's processor (Zen 2) and uses some
//! of its instructions that other processors do not have: `clzero`, `rdpru`,
//! `monitorx` and `mwaitx`, SSE4a's `extrq` and `insertq`, and `rdpid` and
//! `clwb`, which older processors lack. On a host without one, the
//! instruction raises an illegal-instruction exception; [`emulate`], called
//! by the crate's vectored handler on the faulting thread, does its work on
//! the thread's context and steps over it. On AVX-only hosts the separate
//! fallback also handles the title's newer instructions. Other faults go to the
//! caller. The only handled UD2 sites are registered count conversions.
//!
//! The handler runs very often: the title zeroes memory with a `clzero` loop
//! all through a frame, one exception per 64-byte line. So that loop is
//! recognised and done whole in one exception, and Windows is asked as little
//! as possible. Whether memory may be written is asked once per region and
//! remembered per thread ([`Regions`]): a `VirtualQuery` walks the pages of
//! the region it answers for and takes milliseconds in the title's large
//! heaps. Whether the page after the faulting instruction's may be read, once
//! per instruction address ([`Answers`]). Nothing on the path of every
//! exception allocates or blocks.
//!
//! The decoding, the bit-field arithmetic and the loop's arithmetic touch no
//! Windows interface; the rest is compiled for Windows only.

use iced_x86::{Code, Decoder, DecoderError, DecoderOptions, OpKind, Register};
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
#[cfg(windows)]
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_RECORD, FlushInstructionCache, M128A,
};
#[cfg(windows)]
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOCACHE, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOMBINE, PAGE_WRITECOPY, VirtualProtect, VirtualQuery,
};
#[cfg(windows)]
use windows_sys::Win32::System::Performance::QueryPerformanceCounter;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessorNumber};

/// The host's page size: the faulting instruction's page is readable, the
/// next one need not be.
const PAGE: u64 = 0x1000;
/// The line `clzero` zeroes.
const LINE: u64 = 64;
/// The bytes decoded at `Rip`: the zeroing loop's four instructions at their
/// longest (15 bytes each).
const WINDOW: usize = 64;
/// The most bytes one exception zeroes in a loop; the loop resumes with the
/// next exception.
const ZERO_BUDGET: u64 = 1 << 30;
/// The answers a remembered region gives before it is forgotten, so that a
/// region freed or protected meanwhile does not stay writable for long.
const REGION_USES: u32 = 4096;
/// The lengths a `clwb` with a memory operand can have.
const CLWB_LEN: std::ops::RangeInclusive<u64> = 4..=15;
/// The bytes left in the faulting instruction's page from which the caller
/// tells a `clwb` (it reads no further than the page).
const CALLER_READS: u64 = 15;
/// The emulated count from which every power of two is reported.
const REPORT_FROM: u64 = 1 << 16;

/// The arithmetic flags in RFLAGS.
const CF: u32 = 1 << 0;
const PF: u32 = 1 << 2;
const AF: u32 = 1 << 4;
const ZF: u32 = 1 << 6;
const SF: u32 = 1 << 7;
const OF: u32 = 1 << 11;
const ARITHMETIC: u32 = CF | PF | AF | ZF | SF | OF;

/// The instructions handled, by what they do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// `clzero`; with an address-size prefix the address is EAX.
    Clzero {
        addr32: bool,
    },
    /// The title's zeroing loop at `Rip`: `clzero` (64-bit address), `add rax,
    /// 40h`, `cmp rax, limit`, `jb` back to the `clzero`. `limit` is a general
    /// register's number.
    ZeroLoop {
        limit: usize,
    },
    Rdpru,
    /// `rdpid`, into the general register of this number.
    Rdpid {
        reg: usize,
    },
    Monitorx,
    Mwaitx,
    /// `clwb`. `plain`: encoded as the caller's own handling knows it (`66`,
    /// a REX prefix or none, `0F AE`).
    Clwb {
        plain: bool,
    },
    /// SSE4a `extrq` on XMM register `dst`.
    Extrq {
        dst: usize,
        field: Field,
    },
    /// SSE4a `insertq` of XMM register `src`'s low bits into `dst`.
    Insertq {
        dst: usize,
        src: usize,
        field: Field,
    },
    /// A short jump where an instruction faulted: another thread put it over
    /// a `clwb` ([`jump_over`]) after this one faulted on it, so the thread
    /// resumes at the same address. Only the jump that function writes
    /// counts: two bytes, to the end of an instruction a `clwb` can be.
    Replaced,
}

/// Where an `extrq` or `insertq` takes its field's length and index from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// The two immediates, length first.
    Immediate { len: u8, index: u8 },
    /// The source register: its low quadword for `extrq`, its high one for
    /// `insertq` (see [`field_of`]).
    Register(usize),
}

impl Op {
    /// The name in the log, and the bit that says it was logged once.
    fn kind(self) -> (&'static str, u32) {
        match self {
            Op::Clzero { .. } => ("clzero", 1 << 0),
            Op::ZeroLoop { .. } => ("clzero loop", 1 << 1),
            Op::Rdpru => ("rdpru", 1 << 2),
            Op::Rdpid { .. } => ("rdpid", 1 << 3),
            Op::Monitorx => ("monitorx", 1 << 4),
            Op::Mwaitx => ("mwaitx", 1 << 5),
            Op::Clwb { .. } => ("clwb", 1 << 6),
            Op::Extrq { .. } => ("extrq", 1 << 7),
            Op::Insertq { .. } => ("insertq", 1 << 8),
            Op::Replaced => ("replaced clwb", 1 << 9),
        }
    }
}

/// What the bytes at an address are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Decoded {
    /// Reuse the exact decode for both legacy handlers.
    ins: iced_x86::Instruction,
    /// None: nothing of this module's.
    op: Option<Op>,
    /// The address after the instruction, or after the loop's `jb`.
    next: u64,
    /// The bytes ended before the answer was certain: the instruction at
    /// the address, or the loop that may follow a `clzero`, runs past them.
    short: bool,
}

/// What the bytes at `ip` are, decoded in 64-bit mode.
fn classify(bytes: &[u8], ip: u64) -> Decoded {
    let mut decoder = Decoder::with_ip(64, bytes, ip, DecoderOptions::NONE);
    let ins = decoder.decode();
    let short = decoder.last_error() == DecoderError::NoMoreBytes;
    let next = ins.next_ip();
    let xmm = |i: u32| xmm_number(ins.op_register(i));
    let op = match ins.code() {
        Code::Clzeroq => match zero_loop(&mut decoder, ip) {
            Tail::Loop { limit, end } => {
                return Decoded {
                    ins,
                    op: Some(Op::ZeroLoop { limit }),
                    next: end,
                    short: false,
                };
            }
            Tail::Not => Some(Op::Clzero { addr32: false }),
            Tail::Short => {
                return Decoded {
                    ins,
                    op: Some(Op::Clzero { addr32: false }),
                    next,
                    short: true,
                };
            }
        },
        Code::Clzerod => Some(Op::Clzero { addr32: true }),
        Code::Rdpru => Some(Op::Rdpru),
        Code::Rdpid_r64 => gpr_number(ins.op0_register()).map(|reg| Op::Rdpid { reg }),
        Code::Monitorxq | Code::Monitorxd => Some(Op::Monitorx),
        Code::Mwaitx => Some(Op::Mwaitx),
        Code::Clwb_m8 if ins.op0_kind() == OpKind::Memory => Some(Op::Clwb {
            plain: matches!(
                bytes,
                [0x66, 0x0f, 0xae, ..] | [0x66, 0x40..=0x4f, 0x0f, 0xae, ..]
            ),
        }),
        Code::Extrq_xmm_imm8_imm8 => xmm(0).map(|dst| Op::Extrq {
            dst,
            field: Field::Immediate {
                len: ins.immediate8(),
                index: ins.immediate8_2nd(),
            },
        }),
        Code::Extrq_xmm_xmm => match (xmm(0), xmm(1)) {
            (Some(dst), Some(src)) => Some(Op::Extrq {
                dst,
                field: Field::Register(src),
            }),
            _ => None,
        },
        Code::Insertq_xmm_xmm_imm8_imm8 => match (xmm(0), xmm(1)) {
            (Some(dst), Some(src)) => Some(Op::Insertq {
                dst,
                src,
                field: Field::Immediate {
                    len: ins.immediate8(),
                    index: ins.immediate8_2nd(),
                },
            }),
            _ => None,
        },
        Code::Insertq_xmm_xmm => match (xmm(0), xmm(1)) {
            (Some(dst), Some(src)) => Some(Op::Insertq {
                dst,
                src,
                field: Field::Register(src),
            }),
            _ => None,
        },
        Code::Jmp_rel8_64
            if ins.len() == 2 && CLWB_LEN.contains(&ins.near_branch_target().wrapping_sub(ip)) =>
        {
            Some(Op::Replaced)
        }
        // A `monitorx` or `mwaitx` replaced while this thread faulted on it ([`skip_spin`]): `jmp $+3` over the
        // rest of it, or `pause; nop` in its place.
        Code::Jmp_rel8_64 if matches!(bytes, [0xeb, 0x01, 0xfa | 0xfb, ..]) => Some(Op::Replaced),
        Code::Pause if matches!(bytes, [0xf3, 0x90, 0x90, ..]) => Some(Op::Replaced),
        // A zeroing loop replaced while this thread faulted on its `clzero` ([`replace_zero_loop`]): the jump to
        // its code.
        Code::Jmp_rel32_64
            if bytes.first() == Some(&0xe9) && (in_arena(ins.near_branch_target())
                || fields::installed(ip, ins.near_branch_target())) =>
        {
            Some(Op::Replaced)
        }
        _ => None,
    };
    Decoded {
        ins,
        op,
        next,
        short,
    }
}

/// What follows a `clzero`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    /// The zeroing loop, with its limit register's number and the address
    /// after its `jb`.
    Loop {
        limit: usize,
        end: u64,
    },
    Not,
    /// The bytes end before the loop could be told from other code.
    Short,
}

/// Whether the instructions after the `clzero` at `at` (the decoder is past
/// it) are the rest of the zeroing loop.
fn zero_loop(decoder: &mut Decoder<'_>, at: u64) -> Tail {
    // Each step decodes one instruction and checks it; the bytes running out
    // at any step leave the answer open.
    let mut next = || {
        let ins = decoder.decode();
        (decoder.last_error() != DecoderError::NoMoreBytes).then_some(ins)
    };
    let Some(add) = next() else {
        return Tail::Short;
    };
    let adds = matches!(
        add.code(),
        Code::Add_rm64_imm8 | Code::Add_rm64_imm32 | Code::Add_RAX_imm32
    ) && add.op0_kind() == OpKind::Register
        && add.op0_register() == Register::RAX
        && add.try_immediate(1).is_ok_and(|v| v == LINE);
    if !adds {
        return Tail::Not;
    }
    let Some(cmp) = next() else {
        return Tail::Short;
    };
    let limit = match cmp.code() {
        Code::Cmp_rm64_r64 | Code::Cmp_r64_rm64
            if cmp.op0_kind() == OpKind::Register
                && cmp.op1_kind() == OpKind::Register
                && cmp.op0_register() == Register::RAX
                && cmp.op1_register() != Register::RAX =>
        {
            gpr_number(cmp.op1_register())
        }
        _ => None,
    };
    let Some(limit) = limit else { return Tail::Not };
    let Some(jb) = next() else { return Tail::Short };
    if matches!(jb.code(), Code::Jb_rel8_64 | Code::Jb_rel32_64) && jb.near_branch_target() == at {
        Tail::Loop {
            limit,
            end: jb.next_ip(),
        }
    } else {
        Tail::Not
    }
}

/// A 64-bit general register's number in the encoding (RAX 0 to R15 15).
fn gpr_number(reg: Register) -> Option<usize> {
    reg.is_gpr64().then(|| reg.number())
}

/// An XMM register's number, for the 16 a context holds.
fn xmm_number(reg: Register) -> Option<usize> {
    (reg.is_xmm() && reg.number() < 16).then(|| reg.number())
}

/// The mask of a field of this length (six bits; 0 means 64).
fn field_mask(len: u8) -> u64 {
    match len & 63 {
        0 => u64::MAX,
        n => (1 << n) - 1,
    }
}

/// `extrq`: the field of `value` at `index`, moved down to bit 0 and
/// zero-extended. A field that runs past bit 63 gives the bits up to 63.
fn extrq(value: u64, len: u8, index: u8) -> u64 {
    (value >> (index & 63)) & field_mask(len)
}

/// `insertq`: `dst` with its field at `index` replaced by the low bits of
/// `src`. The bits of a field that would run past bit 63 are dropped.
fn insertq(dst: u64, src: u64, len: u8, index: u8) -> u64 {
    let mask = field_mask(len);
    let at = index & 63;
    (dst & !(mask << at)) | ((src & mask) << at)
}

/// A field's length and index as a register holds them: bits 5:0 and 13:8
/// of the quadword (`extrq`'s source's low one, `insertq`'s source's high
/// one).
fn field_of(control: u64) -> (u8, u8) {
    ((control & 63) as u8, ((control >> 8) & 63) as u8)
}

/// The arithmetic flags of `cmp a, b` (of `a - b`).
fn cmp_flags(a: u64, b: u64) -> u32 {
    let r = a.wrapping_sub(b);
    let mut flags = 0;
    if a < b {
        flags |= CF;
    }
    if (r as u8).count_ones().is_multiple_of(2) {
        flags |= PF;
    }
    if (a ^ b ^ r) & 0x10 != 0 {
        flags |= AF;
    }
    if r == 0 {
        flags |= ZF;
    }
    if r >> 63 != 0 {
        flags |= SF;
    }
    if ((a ^ b) & (a ^ r)) >> 63 != 0 {
        flags |= OF;
    }
    flags
}

/// A stretch of the zeroing loop's iterations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    /// Iterations run, 1 or more.
    iterations: u64,
    /// RAX after them.
    rax: u64,
    /// The arithmetic flags of the last one's `cmp`.
    flags: u32,
    /// That `cmp` found RAX below the limit: the loop goes on.
    more: bool,
}

/// The loop's next iterations from `rax`, `max` (1 or more) at most, as the
/// processor runs them: iteration k zeroes the line of `rax + 64k`, then
/// compares `rax + 64(k + 1)` with `limit`, going on while it is below. The
/// lines zeroed are the `iterations` lines from `rax`'s.
fn zero_loop_run(rax: u64, limit: u64, max: u64) -> Run {
    let start = u128::from(rax);
    let line = u128::from(LINE);
    // The iteration whose `cmp` first finds RAX not below, counted without
    // wrapping. RAX cannot wrap before it (a wrap passes every limit), only
    // at it: then the wrapped value is compared, as the processor does, and
    // the loop may go on from there.
    let until_end = (u128::from(limit).saturating_sub(start))
        .div_ceil(line)
        .max(1);
    let iterations = until_end.min(u128::from(max.max(1)));
    let after = (start + line * iterations) as u64;
    Run {
        iterations: iterations as u64,
        rax: after,
        flags: cmp_flags(after, limit),
        more: after < limit,
    }
}

/// Writable regions Windows named, remembered by a thread.
#[derive(Debug, Clone, Copy)]
struct Regions {
    /// Start, end, answers left (0: the slot is empty).
    slots: [(u64, u64, u32); 4],
    /// The slot the next region takes.
    next: usize,
}

impl Regions {
    const EMPTY: Regions = Regions {
        slots: [(0, 0, 0); 4],
        next: 0,
    };

    /// The end of a remembered region that holds `at`; each answer is one of
    /// the region's [`REGION_USES`].
    fn find(&mut self, at: u64) -> Option<u64> {
        let slot = self
            .slots
            .iter_mut()
            .find(|(start, end, uses)| *uses > 0 && *start <= at && at < *end)?;
        slot.2 -= 1;
        Some(slot.1)
    }

    fn remember(&mut self, start: u64, end: u64) {
        let i = self
            .slots
            .iter()
            .position(|s| s.2 == 0)
            .unwrap_or(self.next % self.slots.len());
        if let Some(slot) = self.slots.get_mut(i) {
            *slot = (start, end, REGION_USES);
        }
        self.next = (i + 1) % self.slots.len();
    }
}

/// Answers Windows gave a thread about the page after an instruction's: the
/// instruction's address, and whether that page is readable.
#[derive(Debug, Clone, Copy)]
struct Answers {
    slots: [Option<(u64, bool)>; 4],
    next: usize,
}

impl Answers {
    const EMPTY: Answers = Answers {
        slots: [None; 4],
        next: 0,
    };

    fn get(&self, at: u64) -> Option<bool> {
        self.slots
            .iter()
            .flatten()
            .find(|(a, _)| *a == at)
            .map(|(_, readable)| *readable)
    }

    fn put(&mut self, at: u64, readable: bool) {
        let i = self.next % self.slots.len();
        if let Some(slot) = self.slots.get_mut(i) {
            *slot = Some((at, readable));
        }
        self.next = (i + 1) % self.slots.len();
    }
}

#[cfg(windows)]
thread_local! {
    static REGIONS: std::cell::Cell<Regions> = const { std::cell::Cell::new(Regions::EMPTY) };
    static ANSWERS: std::cell::Cell<Answers> = const { std::cell::Cell::new(Answers::EMPTY) };
}

/// Exceptions handled (diagnostics).
#[cfg(windows)]
static EMULATED: AtomicU64 = AtomicU64::new(0);
/// Questions to Windows about memory (diagnostics).
#[cfg(windows)]
static QUERIES: AtomicU64 = AtomicU64::new(0);
/// Bytes the zeroing loops zeroed (diagnostics).
#[cfg(windows)]
static ZEROED: AtomicU64 = AtomicU64::new(0);
/// Performance-counter ticks spent in [`emulate`] for the instructions done (research: the handler's cost).
#[cfg(windows)]
static TICKS: AtomicU64 = AtomicU64::new(0);
/// The kinds of [`Op`] logged once, by [`Op::kind`]'s bits.
#[cfg(windows)]
static LOGGED: AtomicU32 = AtomicU32::new(0);
/// A thread is replacing a `clwb` (see [`jump_over`]).
#[cfg(windows)]
static REPLACING: AtomicBool = AtomicBool::new(false);

/// Research: the instructions done by kind ([`Op::kind`]'s bit) and by address (a small open table).
#[cfg(windows)]
static KINDS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
#[cfg(windows)]
static SITES: [(AtomicU64, AtomicU64); 512] =
    [const { (AtomicU64::new(0), AtomicU64::new(0)) }; 512];

#[cfg(windows)]
fn count_site(rip: u64, bit: u32) {
    if let Some(k) = KINDS.get(bit.trailing_zeros() as usize) {
        k.fetch_add(1, Relaxed);
    }
    let key = rip | u64::from(bit.trailing_zeros()) << 56;
    let mut i = (rip.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 55) as usize;
    for _ in 0..16 {
        let (addr, n) = &SITES[i % SITES.len()];
        let a = addr.load(Relaxed);
        if a == key
            || (a == 0
                && addr
                    .compare_exchange(0, key, Relaxed, Relaxed)
                    .map_or_else(|x| x == key, |_| true))
        {
            n.fetch_add(1, Relaxed);
            return;
        }
        i += 1;
    }
}

#[cfg(windows)]
fn sites_text() -> String {
    let mut all: Vec<(u64, u64)> = SITES
        .iter()
        .map(|(a, n)| (a.load(Relaxed), n.load(Relaxed)))
        .filter(|s| s.0 != 0)
        .collect();
    all.sort_by_key(|s| std::cmp::Reverse(s.1));
    let kinds: Vec<String> = KINDS
        .iter()
        .enumerate()
        .map(|(i, k)| format!("{i}:{}", k.load(Relaxed)))
        .collect();
    let top: Vec<String> = all
        .iter()
        .take(12)
        .map(|(a, n)| format!("{:#x}/k{} {n}", a & ((1 << 56) - 1), a >> 56))
        .collect();
    let mut text = format!("kinds {} | sites {}", kinds.join(" "), top.join(", "));
    let bmi = bmi::HANDLED.load(Relaxed);
    if bmi != 0 {
        text.push_str(&format!(" | legacy BMI {bmi}"));
    }
    let legacy = legacy::HANDLED.load(Relaxed);
    if legacy != 0 {
        text.push_str(&format!(" | legacy vector and scalar {legacy}"));
    }
    text
}

/// Does the work of the instruction at `ctx.Rip` if it is one the console's
/// processor has and this one may lack. Returns -1
/// (`EXCEPTION_CONTINUE_EXECUTION`) when it did, `ctx` then holding the
/// state the instruction would have left; 0 when it did not, `ctx`
/// unchanged.
///
/// # Safety
/// `ctx` is the faulting thread's context, from the exception being dispatched.
/// `fault` is the associated exception record.
#[cfg(windows)]
pub(crate) unsafe fn emulate(ctx: &mut CONTEXT, fault: &EXCEPTION_RECORD) -> i32 {
    let mut began = 0i64;
    // SAFETY: a plain query.
    unsafe { QueryPerformanceCounter(&mut began) };
    let rip = ctx.Rip;
    let mut bytes = [0u8; WINDOW];
    let room = (PAGE - (rip & (PAGE - 1))).min(WINDOW as u64) as usize;
    // SAFETY: `room` bytes from `Rip` stay inside its page, which the
    // processor fetched the instruction from.
    unsafe { std::ptr::copy_nonoverlapping(rip as *const u8, bytes.as_mut_ptr(), room) };
    let mut decoded = classify(bytes.get(..room).unwrap_or(&[]), rip);
    if decoded.short && room < WINDOW && next_page_readable(rip) {
        // SAFETY: the rest of the window lies in the page after `Rip`'s,
        // which Windows said is readable.
        unsafe { std::ptr::copy_nonoverlapping(rip as *const u8, bytes.as_mut_ptr(), WINDOW) };
        decoded = classify(&bytes, rip);
    }
    if patches() != 0 && matches!(decoded.op, None | Some(Op::Clzero { .. })) {
        // Read again once no thread is replacing code: this read may have met a replacement half written (a
        // `clzero` whose loop is gone, or nothing known).
        let mut spins = 0u32;
        while REPLACING.load(std::sync::atomic::Ordering::Acquire) && spins < 1 << 20 {
            std::hint::spin_loop();
            spins += 1;
        }
        // SAFETY: as above.
        unsafe { std::ptr::copy_nonoverlapping(rip as *const u8, bytes.as_mut_ptr(), room) };
        decoded = classify(bytes.get(..room).unwrap_or(&[]), rip);
        if decoded.short && room < WINDOW && next_page_readable(rip) {
            // SAFETY: as above.
            unsafe { std::ptr::copy_nonoverlapping(rip as *const u8, bytes.as_mut_ptr(), WINDOW) };
            decoded = classify(&bytes, rip);
        }
    }
    let Some(op) = decoded.op else {
        // Only a complete, otherwise unhandled instruction can be a legacy
        // fallback. The decoder may have crossed a readable page boundary.
        let len = decoded.next.wrapping_sub(rip) as usize;
        let done = !decoded.short
            && (1..=15).contains(&len)
            && (bmi::resume(ctx, fault, &decoded.ins)
                // SAFETY: original dispatch context, including OS extended state.
                || unsafe { legacy::resume(ctx, fault, decoded.ins) });
        legacy::startup::record(rip, done, began);
        return if done { -1 } else { 0 };
    };
    // SAFETY: forwarded from the caller.
    if !unsafe { apply(ctx, op, decoded.next) } {
        return 0;
    }
    if matches!(op, Op::Insertq { .. } | Op::Extrq { .. }) && patches() & PATCH_FIELDS != 0 {
        // The current fault was already emulated. Only future visits jump.
        // SAFETY: the faulting instruction is still mapped as above.
        unsafe { fields::install(rip, &bytes[..(decoded.next - rip) as usize], op) };
    }
    let (name, bit) = op.kind();
    count_site(rip, bit);
    if LOGGED.fetch_or(bit, Relaxed) & bit == 0 {
        tracing::debug!(
            at = format_args!("{rip:#x}"),
            "console instruction: emulating {name}"
        );
    }
    let mut ended = 0i64;
    // SAFETY: a plain query.
    unsafe { QueryPerformanceCounter(&mut ended) };
    TICKS.fetch_add(ended.saturating_sub(began) as u64, Relaxed);
    let count = EMULATED.fetch_add(1, Relaxed) + 1;
    if count >= REPORT_FROM && count.is_power_of_two() {
        tracing::debug!(
            emulated = count,
            memory_queries = QUERIES.load(Relaxed),
            zeroed_mib = ZEROED.load(Relaxed) >> 20,
            handler_ticks = TICKS.load(Relaxed),
            sites = %sites_text(),
            "console instructions"
        );
    }
    -1
}

/// Does `op`'s work on `ctx`, `next` the address after it. False when it
/// cannot be done (memory that may not be written), `ctx` then unchanged.
///
/// # Safety
/// As [`emulate`].
#[cfg(windows)]
unsafe fn apply(ctx: &mut CONTEXT, op: Op, next: u64) -> bool {
    match op {
        Op::Clzero { addr32 } => {
            let address = if addr32 {
                ctx.Rax & 0xffff_ffff
            } else {
                ctx.Rax
            };
            let line = address & !(LINE - 1);
            if writable_end(line).is_none() {
                return false;
            }
            // SAFETY: the line lies in a region Windows said is writable
            // (lines are aligned, regions are whole pages).
            unsafe { std::ptr::write_bytes(line as *mut u8, 0, LINE as usize) };
        }
        Op::ZeroLoop { limit } => {
            let reg = limit;
            let Some(limit) = gpr(ctx, limit).map(|r| *r) else {
                return false;
            };
            let head = ctx.Rip;
            // SAFETY: forwarded from the caller.
            let done = unsafe { zero(ctx, limit, next) };
            if done && ctx.Rip == next {
                // SAFETY: the loop's bytes, which the processor fetched and the decoder read.
                unsafe { replace_zero_loop(head, reg, next) };
            }
            return done;
        }
        Op::Rdpru => {
            // MPERF and APERF; any other register reads as zero.
            let value = if ctx.Rcx as u32 <= 1 {
                let mut count = 0i64;
                // SAFETY: writes the counter to a local.
                unsafe { QueryPerformanceCounter(&mut count) };
                count as u64
            } else {
                0
            };
            ctx.Rax = value & 0xffff_ffff;
            ctx.Rdx = value >> 32;
        }
        Op::Rdpid { reg } => {
            // SAFETY: no arguments; reads the thread's processor number.
            let processor = unsafe { GetCurrentProcessorNumber() };
            let Some(r) = gpr(ctx, reg) else { return false };
            *r = u64::from(processor);
        }
        Op::Monitorx => {
            // SAFETY: the instruction's bytes, which the processor fetched.
            unsafe { skip_spin(ctx.Rip, next, false) };
        }
        Op::Mwaitx => {
            std::hint::spin_loop();
            // SAFETY: as above.
            unsafe { skip_spin(ctx.Rip, next, true) };
        }
        Op::Clwb { plain } => {
            let len = next.saturating_sub(ctx.Rip) as usize;
            // SAFETY: the instruction's bytes, which the processor fetched.
            let replaced = unsafe { jump_over(ctx.Rip, len) };
            // One that stays faults at every execution, and the title
            // writes whole buffers back with a loop of them: the caller
            // does such a loop in one exception, so it is left to the
            // caller wherever the caller knows it: in its plain encoding,
            // with enough of the page left for the caller to read.
            if !replaced && plain && PAGE - (ctx.Rip & (PAGE - 1)) >= CALLER_READS {
                return false;
            }
        }
        Op::Extrq { dst, field } => {
            // SAFETY: an exception's context carries the XMM registers.
            let xmm = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
            let (len, index) = match field {
                Field::Immediate { len, index } => (len, index),
                Field::Register(src) => match xmm.get(src) {
                    Some(s) => field_of(s.Low),
                    None => return false,
                },
            };
            let Some(d) = xmm.get_mut(dst) else {
                return false;
            };
            *d = M128A {
                Low: extrq(d.Low, len, index),
                High: 0,
            };
        }
        Op::Insertq { dst, src, field } => {
            // SAFETY: as above.
            let xmm = unsafe { &mut ctx.Anonymous.FltSave.XmmRegisters };
            let Some(&s) = xmm.get(src) else { return false };
            let (len, index) = match field {
                Field::Immediate { len, index } => (len, index),
                Field::Register(_) => field_of(s.High as u64),
            };
            let Some(d) = xmm.get_mut(dst) else {
                return false;
            };
            *d = M128A {
                Low: insertq(d.Low, s.Low, len, index),
                High: 0,
            };
        }
        Op::Replaced => return true,
    }
    ctx.Rip = next;
    true
}

/// The zeroing loop at `ctx.Rip`, `end` the address after its `jb`: runs
/// it to its end, region by region, or until a line that may not be written
/// or [`ZERO_BUDGET`]; then `Rip` stays at the `clzero` and the loop goes on
/// from there (with a fault of the processor's own at a line it may not
/// write). False when not even the first line may be written.
///
/// # Safety
/// As [`emulate`].
#[cfg(windows)]
unsafe fn zero(ctx: &mut CONTEXT, limit: u64, end: u64) -> bool {
    let mut rax = ctx.Rax;
    let mut flags = None;
    let mut zeroed = 0u64;
    let mut done = false;
    while zeroed < ZERO_BUDGET {
        let line = rax & !(LINE - 1);
        let Some(region_end) = writable_end(line) else {
            break;
        };
        let fits = region_end.saturating_sub(line) / LINE;
        let run = zero_loop_run(rax, limit, fits.min((ZERO_BUDGET - zeroed) / LINE));
        let bytes = run.iterations * LINE;
        // SAFETY: `run.iterations` lines from `line`'s, which fit in the
        // writable region that holds it.
        unsafe { std::ptr::write_bytes(line as *mut u8, 0, bytes as usize) };
        zeroed += bytes;
        rax = run.rax;
        flags = Some(run.flags);
        if !run.more {
            done = true;
            break;
        }
    }
    let Some(flags) = flags else { return false };
    ZEROED.fetch_add(zeroed, Relaxed);
    ctx.Rax = rax;
    ctx.EFlags = (ctx.EFlags & !ARITHMETIC) | flags;
    if done {
        ctx.Rip = end;
    }
    true
}

/// The general register of this number in `ctx`.
#[cfg(windows)]
fn gpr(ctx: &mut CONTEXT, number: usize) -> Option<&mut u64> {
    Some(match number {
        0 => &mut ctx.Rax,
        1 => &mut ctx.Rcx,
        2 => &mut ctx.Rdx,
        3 => &mut ctx.Rbx,
        4 => &mut ctx.Rsp,
        5 => &mut ctx.Rbp,
        6 => &mut ctx.Rsi,
        7 => &mut ctx.Rdi,
        8 => &mut ctx.R8,
        9 => &mut ctx.R9,
        10 => &mut ctx.R10,
        11 => &mut ctx.R11,
        12 => &mut ctx.R12,
        13 => &mut ctx.R13,
        14 => &mut ctx.R14,
        15 => &mut ctx.R15,
        _ => return None,
    })
}

/// What Windows says of the region that holds `at`.
#[cfg(windows)]
fn query(at: u64) -> Option<MEMORY_BASIC_INFORMATION> {
    QUERIES.fetch_add(1, Relaxed);
    // SAFETY: the structure is plain data, which VirtualQuery fills.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<MEMORY_BASIC_INFORMATION>();
    // SAFETY: asks about an address, any address, into a local.
    (unsafe { VirtualQuery(at as *const _, &mut info, size) } != 0).then_some(info)
}

/// The end of the writable region that holds `at`, or None if `at` may not
/// be written. Writable: committed, read-write or execute-read-write (a
/// caching modifier aside; a guard page is not). Asks Windows only when the
/// thread remembers no such region.
#[cfg(windows)]
fn writable_end(at: u64) -> Option<u64> {
    let remembered = REGIONS.try_with(|r| {
        let mut regions = r.get();
        let end = regions.find(at);
        r.set(regions);
        end
    });
    if let Ok(Some(end)) = remembered {
        return Some(end);
    }
    let info = query(at)?;
    let protect = info.Protect & !(PAGE_NOCACHE | PAGE_WRITECOMBINE);
    if info.State != MEM_COMMIT || (protect != PAGE_READWRITE && protect != PAGE_EXECUTE_READWRITE)
    {
        return None;
    }
    let start = info.BaseAddress as u64;
    let end = start.saturating_add(info.RegionSize as u64);
    let _ = REGIONS.try_with(|r| {
        let mut regions = r.get();
        regions.remember(start, end);
        r.set(regions);
    });
    Some(end)
}

/// Whether the page after the one holding `rip` is readable, asked once per
/// address and thread.
#[cfg(windows)]
fn next_page_readable(rip: u64) -> bool {
    if let Ok(Some(readable)) = ANSWERS.try_with(|a| a.get().get(rip)) {
        return readable;
    }
    let page = (rip & !(PAGE - 1)).wrapping_add(PAGE);
    let readable = query(page).is_some_and(|info| {
        let readable = [
            PAGE_READONLY,
            PAGE_READWRITE,
            PAGE_WRITECOPY,
            PAGE_EXECUTE_READ,
            PAGE_EXECUTE_READWRITE,
            PAGE_EXECUTE_WRITECOPY,
        ];
        info.State == MEM_COMMIT
            && info.Protect & PAGE_GUARD == 0
            && readable.contains(&(info.Protect & 0xff))
    });
    let _ = ANSWERS.try_with(|a| {
        let mut answers = a.get();
        answers.put(rip, readable);
        a.set(answers);
    });
    readable
}

/// The code that does a replaced zeroing loop (`clzero` at `head`, `add rax, 64`, `cmp rax, <limit>`, `jb head`,
/// ending at `end`) at `stub`, the loop's own instructions done as the handler does them ([`zero_loop_run`]): the
/// loop runs at least once, and while RAX stays below the limit; the lines of RAX's first value on are zeroed,
/// RAX ends past them and the flags are those of the loop's last `cmp`. Every other register and the direction
/// flag are as they were. `None` for the limit in RAX or RSP, or an `end` out of a 32-bit jump's reach.
fn zero_loop_stub(limit: usize, stub: u64, end: u64) -> Option<([u8; 96], usize)> {
    if limit == 0 || limit == 4 || limit > 15 {
        return None;
    }
    let low = (limit & 7) as u8;
    let high = (limit >> 3) as u8;
    // No allocation: this runs in the exception handler.
    struct Code96 {
        bytes: [u8; 96],
        len: usize,
    }
    impl Code96 {
        fn extend_from_slice(&mut self, more: &[u8]) {
            let end = (self.len + more.len()).min(96);
            let n = end - self.len;
            self.bytes[self.len..end].copy_from_slice(&more[..n]);
            self.len = end;
        }
        fn push(&mut self, b: u8) {
            self.extend_from_slice(&[b]);
        }
        fn len(&self) -> usize {
            self.len
        }
    }
    let mut code = Code96 {
        bytes: [0; 96],
        len: 0,
    };
    code.extend_from_slice(&[0x9c, 0x51, 0x57, 0x52]); // pushfq; push rcx; push rdi; push rdx
    code.extend_from_slice(&[0x48 | high, 0x8b, 0xd0 | low]); // mov rdx, <limit>
    code.extend_from_slice(&[0x48, 0x89, 0xd1]); // mov rcx, rdx
    code.extend_from_slice(&[0x48, 0x29, 0xc1]); // sub rcx, rax
    code.extend_from_slice(&[0x76, 0x0a]); // jbe .one (limit not above rax: once)
    code.extend_from_slice(&[0x48, 0x83, 0xc1, 0x3f]); // add rcx, 63
    code.extend_from_slice(&[0x48, 0xc1, 0xe9, 0x06]); // shr rcx, 6
    code.extend_from_slice(&[0xeb, 0x05]); // jmp .go
    code.extend_from_slice(&[0xb9, 0x01, 0x00, 0x00, 0x00]); // .one: mov ecx, 1
    code.extend_from_slice(&[0x48, 0x89, 0xc7]); // .go: mov rdi, rax
    code.extend_from_slice(&[0x48, 0x83, 0xe7, 0xc0]); // and rdi, -64
    code.extend_from_slice(&[0x48, 0x89, 0xca]); // mov rdx, rcx
    code.extend_from_slice(&[0x48, 0xc1, 0xe2, 0x06]); // shl rdx, 6
    code.extend_from_slice(&[0x48, 0x01, 0xd0]); // add rax, rdx
    code.extend_from_slice(&[0x48, 0xc1, 0xe1, 0x06]); // shl rcx, 6
    code.extend_from_slice(&[0x50, 0x31, 0xc0, 0xfc, 0xf3, 0xaa, 0x58]); // push rax; xor eax, eax; cld; rep stosb; pop rax
    code.extend_from_slice(&[0x5a, 0x5f, 0x59, 0x9d]); // pop rdx; pop rdi; pop rcx; popfq
    code.extend_from_slice(&[0x48 | (high << 2), 0x39, 0xc0 | (low << 3)]); // cmp rax, <limit>
    let after = stub.wrapping_add(code.len() as u64 + 5);
    let jump = i32::try_from(end.wrapping_sub(after) as i64).ok()?;
    code.push(0xe9); // jmp end
    code.extend_from_slice(&jump.to_le_bytes());
    (code.len() < 96).then_some((code.bytes, code.len()))
}

/// Where replaced zeroing loops' code goes: a block of ours near the title's code, filled from the start.
#[cfg(windows)]
static ARENA: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
static ARENA_USED: AtomicU64 = AtomicU64::new(0);
const ARENA_LEN: u64 = 0x1_0000;
/// Every block taken for replaced zeroing loops' code (0: none yet), so that a jump into one is known for ours.
static ARENAS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

/// Whether `at` is in a block of replaced zeroing loops' code.
fn in_arena(at: u64) -> bool {
    ARENAS
        .iter()
        .map(|a| a.load(std::sync::atomic::Ordering::Acquire))
        .take_while(|&a| a != 0)
        .any(|a| at.wrapping_sub(a) < ARENA_LEN)
}
/// Zeroing loops replaced so far.
#[cfg(windows)]
static LOOPS_REPLACED: AtomicU64 = AtomicU64::new(0);

/// Whether a branch of the function holding `head` lands inside the jump that would replace the loop there
/// (its five bytes past the first), or the function cannot be told: then the loop stays.
#[cfg(windows)]
fn branched_into(head: u64) -> Option<&'static str> {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlLookupFunctionEntry;
    let mut image = 0u64;
    // SAFETY: a lookup in the process's function tables.
    let entry = unsafe { RtlLookupFunctionEntry(head, &mut image, std::ptr::null_mut()) };
    // SAFETY: the entry the lookup returned.
    let found = if entry.is_null() {
        // (The title's image: Windows has no table for it; its own `.pdata` is read.)
        function_in_image(head)
    } else {
        Some(unsafe {
            (
                image + u64::from((*entry).BeginAddress),
                image + u64::from((*entry).EndAddress),
            )
        })
    };
    let Some((begin, end)) = found else {
        return Some("no function table entry");
    };
    if end <= begin || end - begin > 1 << 20 || head < begin || head >= end {
        return Some("its function entry does not hold it");
    }
    // SAFETY: the function's code, mapped as its table entry says.
    let bytes = unsafe { std::slice::from_raw_parts(begin as *const u8, (end - begin) as usize) };
    let mut decoder = Decoder::with_ip(64, bytes, begin, DecoderOptions::NONE);
    while decoder.can_decode() {
        let ins = decoder.decode();
        if ins.is_invalid() {
            continue;
        }
        let target = match ins.op0_kind() {
            OpKind::NearBranch64 => ins.near_branch_target(),
            _ => continue,
        };
        if target > head && target < head + 5 {
            return Some("a branch of its function lands inside the jump");
        }
    }
    None
}

/// The bounds of the function (its `.pdata` entry) holding `at`, from the headers of the image mapped around it; for
/// code outside every entry (leaf functions have none: the title's zeroing loops are in one), the stretch between
/// the entries around it, which holds that function whole.
#[cfg(windows)]
fn function_in_image(at: u64) -> Option<(u64, u64)> {
    // SAFETY: queries, then reads of the image's headers and exception table, checked to lie inside the image.
    unsafe {
        let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        if VirtualQuery(
            at as *const _,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        ) == 0
        {
            return None;
        }
        let base = info.AllocationBase as u64;
        let u16_at = |o: u64| std::ptr::read_unaligned((base + o) as *const u16);
        let u32_at = |o: u64| std::ptr::read_unaligned((base + o) as *const u32);
        if base == 0 || u16_at(0) != 0x5a4d {
            return None;
        }
        let pe = u64::from(u32_at(0x3c));
        if pe > 0x1000 || u32_at(pe) != 0x4550 {
            return None;
        }
        let optional = pe + 24;
        // PE32+ only; the exception table is data directory 3.
        if u16_at(optional) != 0x20b {
            return None;
        }
        let size = u64::from(u32_at(optional + 56));
        let (table, table_len) = (
            u64::from(u32_at(optional + 112 + 3 * 8)),
            u64::from(u32_at(optional + 112 + 3 * 8 + 4)),
        );
        if at - base >= size || table == 0 || table + table_len > size {
            return None;
        }
        let rva = (at - base) as u32;
        let entries = std::slice::from_raw_parts(
            (base + table) as *const [u32; 3],
            (table_len / 12) as usize,
        );
        let next = entries.partition_point(|e| e[0] <= rva);
        let i = next.checked_sub(1)?;
        let [begin, end, _] = entries[i];
        if rva < end {
            return Some((base + u64::from(begin), base + u64::from(end)));
        }
        let [after, ..] = *entries.get(next)?;
        Some((base + u64::from(end), base + u64::from(after)))
    }
}

/// Says once for each reason (`bit`) why a zeroing loop was not replaced.
#[cfg(windows)]
fn refused(head: u64, bit: u32, why: &str) {
    static SAID: AtomicU32 = AtomicU32::new(0);
    if SAID.fetch_or(1 << bit, Relaxed) & 1 << bit == 0 {
        tracing::debug!(
            at = format_args!("{head:#x}"),
            "console instruction: zeroing loop kept: {why}"
        );
    }
}

/// Replaces the zeroing loop at `head` (limit register `limit`, ending at `end`), just done by the handler, by a
/// jump to code of ours that does what the handler does ([`zero_loop_stub`]), so that it no longer faults. The
/// jump's five bytes go in one atomic store (they must share an aligned 8-byte word); no thread can be inside
/// them meanwhile on a processor without `clzero` (each pass faults at its first byte and the handler sends it
/// on to `head` or past `end`). Not where a branch of its function lands inside them. Nothing happens where any
/// of this cannot be had: the loop stays and is done in software as before.
///
/// # Safety
/// The bytes from `head` to `end` are the loop, code of the process.
#[cfg(windows)]
unsafe fn replace_zero_loop(head: u64, limit: usize, end: u64) {
    let word = head & !7;
    let offset = head - word;
    if patches() & PATCH_LOOPS == 0 {
        return;
    }
    if offset + 5 > 8 || end.wrapping_sub(head) < 5 {
        return refused(head, 0, "the jump would cross an aligned 8-byte word");
    }
    // SAFETY: the loop's first byte, per the caller.
    if unsafe { std::ptr::read(head as *const [u8; 3]) } != [0x0f, 0x01, 0xfc] {
        return refused(head, 1, "not a clzero there any more");
    }
    if let Some(why) = branched_into(head) {
        return refused(head, 2, why);
    }
    if REPLACING.swap(true, std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let reach = |a: u64, b: u64| a.abs_diff(b) < 0x7000_0000;
    let mut arena = ARENA.load(Relaxed);
    let used = ARENA_USED.load(Relaxed);
    if arena == 0 || !reach(arena, head) || used + 96 > ARENA_LEN {
        if ARENAS[ARENAS.len() - 1].load(Relaxed) != 0 {
            // Every block is taken: no more loops are replaced.
            REPLACING.store(false, std::sync::atomic::Ordering::Release);
            return;
        }
        arena = match crate::tls::near_block(head as usize, 0, ARENA_LEN as usize) {
            Ok(p) => p as u64,
            Err(_) => 0,
        };
        let mut protect = 0;
        // SAFETY: our fresh block, made executable (and kept writable for the next loops' code).
        if arena != 0
            && unsafe {
                VirtualProtect(
                    arena as *const _,
                    ARENA_LEN as usize,
                    PAGE_EXECUTE_READWRITE,
                    &mut protect,
                )
            } == 0
        {
            arena = 0;
        }
        if arena != 0 {
            match ARENAS.iter().find(|a| a.load(Relaxed) == 0) {
                Some(slot) => slot.store(arena, std::sync::atomic::Ordering::Release),
                // (Not known for ours, so not used: no more loops are replaced.)
                None => arena = 0,
            }
        }
        ARENA.store(arena, Relaxed);
        ARENA_USED.store(0, Relaxed);
    }
    let used = ARENA_USED.load(Relaxed);
    let stub = arena + used;
    let jump = i32::try_from(stub.wrapping_sub(head + 5) as i64).ok();
    if let (true, Some(jump), Some((code, len))) =
        (arena != 0, jump, zero_loop_stub(limit, stub, end))
    {
        let mut new = [0xe9u8, 0, 0, 0, 0];
        new[1..].copy_from_slice(&jump.to_le_bytes());
        let (mut mask, mut value) = (0u64, 0u64);
        for (i, &b) in new.iter().enumerate() {
            let shift = 8 * (offset as usize + i);
            mask |= 0xff << shift;
            value |= u64::from(b) << shift;
        }
        let mut protect = 0;
        // SAFETY: the stub goes into our block first, then the jump to it into an aligned word of the loop's code,
        // made writable while it changes and given its protection back.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, len);
            FlushInstructionCache(GetCurrentProcess(), stub as *const _, len);
            ARENA_USED.store(used + (len as u64).next_multiple_of(16), Relaxed);
            if VirtualProtect(word as *const _, 8, PAGE_EXECUTE_READWRITE, &mut protect) != 0 {
                let cell = AtomicU64::from_ptr(word as *mut u64);
                let _ = cell.fetch_update(Relaxed, Relaxed, |v| Some((v & !mask) | value));
                VirtualProtect(word as *const _, 8, protect, &mut protect);
                FlushInstructionCache(GetCurrentProcess(), head as *const _, 5);
                let n = LOOPS_REPLACED.fetch_add(1, Relaxed) + 1;
                tracing::debug!(
                    at = format_args!("{head:#x}"),
                    stub = format_args!("{stub:#x}"),
                    replaced = n,
                    "console instruction: zeroing loop replaced"
                );
            } else {
                refused(head, 3, "its code could not be made writable");
            }
        }
    } else {
        refused(
            head,
            4,
            if arena == 0 {
                "no block of ours near it"
            } else if jump.is_none() {
                "our block out of reach"
            } else {
                "no code for its limit register"
            },
        );
    }
    REPLACING.store(false, std::sync::atomic::Ordering::Release);
}

/// Reads the settings the handler goes by, before it is installed.
#[cfg(windows)]
pub(crate) fn read_settings() {
    patches();
    legacy::activate();
}

/// [`patches`]: zeroing loops replaced by code of ours ([`replace_zero_loop`]).
#[cfg(windows)]
const PATCH_LOOPS: u32 = 1;
/// [`patches`]: `monitorx` and `mwaitx` replaced in place ([`skip_spin`]). Not by default: the title's waits then
/// spin without the exception's pause between tries; measured neutral so far (07.2, Intel host, runs cp-*).
#[cfg(windows)]
const PATCH_SPINS: u32 = 2;

#[cfg(windows)]
const PATCH_FIELDS: u32 = 4;
mod fields;
#[cfg(windows)]
pub(crate) mod bmi;
#[cfg(windows)]
pub(crate) mod legacy;

/// What is replaced in the title's code where it faults (`JAXE_CONSOLE_PATCH`, bits: 1 zeroing loops, 2 spin
/// waits, 4 immediate SSE4a fields). Zero disables all three.
#[cfg(windows)]
fn patches() -> u32 {
    static ON: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("JAXE_CONSOLE_PATCH")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(PATCH_LOOPS | PATCH_FIELDS)
            & if fields::supported() { u32::MAX } else { !PATCH_FIELDS }
    })
}

/// Spin-wait instructions replaced so far.
#[cfg(windows)]
static SPINS_REPLACED: AtomicU64 = AtomicU64::new(0);

/// Replaces the 3-byte `monitorx` or `mwaitx` at `at` (`next` the address after it) by what it is done as here,
/// so that it no longer faults: a `monitorx` (nothing to do here) by `jmp $+3`, one byte written (`EB` over its
/// `0F`; its `01` is the jump's displacement); a `mwaitx` (one `pause` here) by `pause; nop`, its three bytes in
/// one atomic store where they share an aligned 8-byte word, else by the same jump. Another thread sees the old
/// instruction or the new one whole; one that faulted on the old finds the new and runs it ([`Op::Replaced`]).
/// One thread replaces at a time; the page gets its protection back. Nothing happens where any of this cannot
/// be had: the instruction stays and is done in software as before.
///
/// # Safety
/// The bytes from `at` to `next` are code of the process.
#[cfg(windows)]
unsafe fn skip_spin(at: u64, next: u64, wait: bool) {
    if next.wrapping_sub(at) != 3 || patches() & PATCH_SPINS == 0 {
        return;
    }
    // SAFETY: the instruction's bytes, per the caller.
    let old: [u8; 3] = unsafe { std::ptr::read_unaligned(at as *const [u8; 3]) };
    if old != [0x0f, 0x01, if wait { 0xfb } else { 0xfa }] {
        return;
    }
    let word = at & !7;
    let offset = (at - word) as usize;
    let new: &[u8] = if wait && offset + 3 <= 8 {
        &[0xf3, 0x90, 0x90]
    } else {
        &[0xeb]
    };
    if REPLACING.swap(true, std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let (mut mask, mut value) = (0u64, 0u64);
    for (i, &b) in new.iter().enumerate() {
        let shift = 8 * (offset + i);
        mask |= 0xff << shift;
        value |= u64::from(b) << shift;
    }
    let mut protect = 0;
    // SAFETY: an aligned word of code, made writable while it changes and given its protection back; the store
    // is atomic, so a thread running the code sees the old instruction or the new one.
    unsafe {
        if VirtualProtect(word as *const _, 8, PAGE_EXECUTE_READWRITE, &mut protect) != 0 {
            let cell = AtomicU64::from_ptr(word as *mut u64);
            let _ = cell.fetch_update(Relaxed, Relaxed, |v| Some((v & !mask) | value));
            VirtualProtect(word as *const _, 8, protect, &mut protect);
            FlushInstructionCache(GetCurrentProcess(), at as *const _, 3);
            let n = SPINS_REPLACED.fetch_add(1, Relaxed) + 1;
            tracing::debug!(
                at = format_args!("{at:#x}"),
                wait,
                replaced = n,
                "console instruction: spin-wait replaced in place"
            );
        }
    }
    REPLACING.store(false, std::sync::atomic::Ordering::Release);
}

/// Puts a short jump to the next instruction over the first two bytes of
/// the `len`-byte instruction at `at`, so that a `clwb` there does not fault
/// again. Another thread may be running the same code, so the two bytes
/// change in one atomic store, which it sees whole or not at all (one that
/// faulted before it finds the jump and resumes: [`Op::Replaced`]); that
/// needs them inside one aligned 8-byte word, as they are at seven addresses
/// of eight. One thread replaces at a time, so that each gives the page back
/// the protection it found. False where any of this cannot be had: the
/// instruction is as it was.
///
/// # Safety
/// `len` bytes at `at` are code of the process.
#[cfg(windows)]
unsafe fn jump_over(at: u64, len: usize) -> bool {
    let word = at & !7;
    let shift = 8 * (at - word);
    // `EB rel8`: the displacement counts from the jump's end.
    let Some(Ok(displacement)) = len.checked_sub(2).map(i8::try_from) else {
        return false;
    };
    if shift > 48 {
        return false;
    }
    if REPLACING.swap(true, std::sync::atomic::Ordering::Acquire) {
        return false;
    }
    let jump = (0xeb | u64::from(displacement as u8) << 8) << shift;
    let mask = 0xffff << shift;
    let mut old = 0;
    // SAFETY: an aligned word of code, made writable while it changes and
    // given its protection back; the store is atomic, so a thread running
    // the code sees the old instruction or the jump.
    let replaced = unsafe {
        let writable = VirtualProtect(word as *const _, 8, PAGE_EXECUTE_READWRITE, &mut old) != 0;
        if writable {
            let cell = AtomicU64::from_ptr(word as *mut u64);
            let _ = cell.fetch_update(Relaxed, Relaxed, |v| Some((v & !mask) | jump));
            VirtualProtect(word as *const _, 8, old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), at as *const _, 2);
        }
        writable
    };
    REPLACING.store(false, std::sync::atomic::Ordering::Release);
    replaced
}

#[cfg(test)]
mod spin_tests {
    use super::*;

    #[test]
    fn spin_waits_and_their_replacements() {
        let ip = 0x1000;
        assert_eq!(
            classify(&[0x0f, 0x01, 0xfa, 0x90], ip).op,
            Some(Op::Monitorx)
        );
        assert_eq!(classify(&[0x0f, 0x01, 0xfb, 0x90], ip).op, Some(Op::Mwaitx));
        assert_eq!(
            classify(&[0xeb, 0x01, 0xfa, 0x90], ip).op,
            Some(Op::Replaced)
        );
        assert_eq!(
            classify(&[0xeb, 0x01, 0xfb, 0x90], ip).op,
            Some(Op::Replaced)
        );
        assert_eq!(
            classify(&[0xf3, 0x90, 0x90, 0xcc], ip).op,
            Some(Op::Replaced)
        );
        // A plain short jump elsewhere, or a lone pause, is nothing of ours.
        assert_eq!(classify(&[0xeb, 0x01, 0x90, 0x90], ip).op, None);
        assert_eq!(classify(&[0xf3, 0x90, 0xcc, 0xcc], ip).op, None);
    }
}

#[cfg(all(test, windows))]
mod zero_loop_tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualAlloc, VirtualFree};

    /// Runs the stub: `mov rax, cursor; mov <limit>, limit; jmp stub` ... `end: ret`, giving RAX back.
    fn run(reg: usize, cursor: u64, limit: u64) -> u64 {
        // SAFETY: a fresh executable page of ours, written then called as a function of no arguments.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | 0x2000,
                PAGE_EXECUTE_READWRITE,
            ) as *mut u8;
            assert!(!page.is_null());
            let base = page as u64;
            let mut c = Vec::new();
            // Keep the nonvolatile registers the stub may name safe: push/pop them around.
            c.extend_from_slice(&[
                0x53, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57,
            ]);
            c.extend_from_slice(&[0x48, 0xb8]);
            c.extend_from_slice(&cursor.to_le_bytes());
            c.extend_from_slice(&[0x48 | (reg >> 3) as u8, 0xb8 + (reg & 7) as u8]);
            c.extend_from_slice(&limit.to_le_bytes());
            let jmp_at = base + c.len() as u64;
            let stub = base + 0x200;
            c.push(0xe9);
            c.extend_from_slice(&((stub as i64 - (jmp_at as i64 + 5)) as i32).to_le_bytes());
            std::ptr::copy_nonoverlapping(c.as_ptr(), page, c.len());
            let end = base + 0x100;
            // end: pop the nonvolatile registers back; ret
            let tail = [
                0x41, 0x5f, 0x41, 0x5e, 0x41, 0x5d, 0x41, 0x5c, 0x5f, 0x5e, 0x5b, 0xc3,
            ];
            std::ptr::copy_nonoverlapping(tail.as_ptr(), page.add(0x100), tail.len());
            let (code, len) = zero_loop_stub(reg, stub, end).expect("a stub");
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.add(0x200), len);
            let f: extern "C" fn() -> u64 = std::mem::transmute(page);
            let rax = f();
            VirtualFree(page.cast(), 0, MEM_RELEASE);
            rax
        }
    }

    #[test]
    fn stub_zeroes_as_the_handler_does() {
        for reg in [1usize, 2, 3, 6, 7, 8, 11, 15] {
            for (from, lines) in [(0usize, 1u64), (3, 1), (5, 4), (64, 7), (17, 0)] {
                let mut buf = vec![0xaau8; 64 * 16];
                let at = (buf.as_mut_ptr() as u64).next_multiple_of(64) + 64 + from as u64;
                let limit = at + lines * 64 - from.min(1) as u64;
                let want = zero_loop_run(at, limit, u64::MAX);
                let rax = run(reg, at, limit);
                assert_eq!(rax, want.rax, "reg {reg} from {from} lines {lines}");
                let first = (at & !63) - buf.as_ptr() as u64;
                for (i, b) in buf.iter().enumerate() {
                    let i = i as u64;
                    let zeroed = i >= first && i < first + want.iterations * 64;
                    assert_eq!(*b == 0, zeroed, "reg {reg} byte {i}");
                }
            }
        }
        assert!(zero_loop_stub(0, 0, 0).is_none());
        assert!(zero_loop_stub(4, 0, 0).is_none());
    }
}

#[cfg(test)]
mod replaced_jump_tests {
    use super::*;

    #[test]
    fn a_jump_into_our_block_is_a_replaced_loop() {
        let block = 0x7ff0_0000_0000u64;
        let _ = ARENAS[0].compare_exchange(0, block, std::sync::atomic::Ordering::Release, Relaxed);
        let block = ARENAS[0].load(Relaxed);
        let ip = block - 0x1000;
        let rel = ((block + 0x40) as i64 - (ip as i64 + 5)) as i32;
        let mut bytes = vec![0xe9];
        bytes.extend_from_slice(&rel.to_le_bytes());
        bytes.extend_from_slice(&[0x90; 8]);
        assert_eq!(classify(&bytes, ip).op, Some(Op::Replaced));
        let far = (-0x2000i32).to_le_bytes();
        let other = [0xe9, far[0], far[1], far[2], far[3], 0x90, 0x90];
        assert_eq!(classify(&other, ip).op, None);
    }
}
