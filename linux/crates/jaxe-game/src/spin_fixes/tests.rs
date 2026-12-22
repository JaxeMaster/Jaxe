use super::frameheap::{align_down, align_up, bump, lcm};
use super::*;

use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};
use jaxe_linux::mem::{Access, Mapping};

fn decode(at: usize, bytes: &[u8]) -> Vec<Instruction> {
    let mut decoder = Decoder::with_ip(64, bytes, at as u64, DecoderOptions::NONE);
    let mut all = Vec::new();
    while decoder.can_decode() {
        let ins = decoder.decode();
        assert!(!ins.is_invalid(), "invalid code at {:#x}", ins.ip());
        all.push(ins);
    }
    all
}

/// Code of our own, readable and executable, at a fixed spot of one mapping.
fn code(pieces: &[(usize, &[u8])]) -> Mapping {
    let len = pieces.iter().map(|(at, c)| at + c.len()).max().unwrap();
    let mut map = Mapping::anonymous(len, Access::ReadWrite).unwrap();
    let bytes = map.as_mut_slice().unwrap();
    bytes.fill(0xCC);
    for (at, c) in pieces {
        bytes[*at..*at + c.len()].copy_from_slice(c);
    }
    map.protect(0..len, Access::ReadExecute).unwrap();
    map
}

#[test]
fn the_original_spin_phase_is_the_one_compared() {
    let all = decode(CRITICAL_SPIN_AT, &CRITICAL_SPIN);
    assert_eq!(all.iter().map(|i| i.len()).sum::<usize>(), CRITICAL_SPIN.len());
    let targets: Vec<_> = all.iter().filter(|i| i.is_jcc_short_or_near()).map(|i| i.near_branch_target() as usize).collect();
    assert_eq!(targets, [CRITICAL_SLOW, CRITICAL_ACQUIRED, CRITICAL_SPIN_AT + 14]);
    let call = all.iter().find(|i| i.mnemonic() == Mnemonic::Call).unwrap();
    assert_eq!(call.near_branch_target(), 0x4F4_B620, "the pause leaf");
}

const SLOW_AT: usize = 0x100;
const STUB_AT: usize = 0x200;

/// The stub over a mapping whose `base + 0x4BAB` answers 1 and `base + 0x4BDF` answers 2.
fn critical_stub() -> (Mapping, usize) {
    let slow: &[u8] = &[0xB8, 1, 0, 0, 0, 0xC3];
    let acquired: &[u8] = &[0xB8, 2, 0, 0, 0, 0xC3];
    let len = STUB_AT + critical_spin_stub(0).len();
    let mut map = Mapping::anonymous(len, Access::ReadWrite).unwrap();
    let base = (map.addr() + SLOW_AT).wrapping_sub(CRITICAL_SLOW);
    let stub = critical_spin_stub(base);
    let bytes = map.as_mut_slice().unwrap();
    bytes.fill(0xCC);
    for (at, c) in [(SLOW_AT, slow), (SLOW_AT + CRITICAL_ACQUIRED - CRITICAL_SLOW, acquired), (STUB_AT, &stub[..])] {
        bytes[at..at + c.len()].copy_from_slice(c);
    }
    let all = bytes.len();
    map.protect(0..all, Access::ReadExecute).unwrap();
    let at = map.addr() + STUB_AT;
    (map, at)
}

/// Runs the stub as the lock's spin phase: RSI the lock, R15 the owner word wanted, EBP the
/// count. Answers which way it left (1 slow, 2 acquired) and what EBP was then.
fn spin(stub: usize, lock: &AtomicU64, want: u64, count: u32) -> (u64, u32) {
    let way: u64;
    let left: u64;
    // SAFETY: the stub touches RAX, R14, EBP and the flags, and leaves by a jump to code that
    // returns to the call; RBP is saved and put back around it.
    unsafe {
        std::arch::asm!(
            "push rbp",
            "mov ebp, {count:e}",
            "call {stub}",
            "mov {left}, rbp",
            "pop rbp",
            stub = in(reg) stub,
            count = in(reg) count,
            left = out(reg) left,
            in("rsi") lock.as_ptr(),
            in("r15") want,
            out("rax") way,
            out("r14") _,
        );
    }
    (way, left as u32)
}

#[test]
fn a_free_lock_is_taken_at_once() {
    let (_map, stub) = critical_stub();
    let lock = AtomicU64::new(CS_FREE);
    let want = (7u64 << 32) | 1;
    let (way, left) = spin(stub, &lock, want, 1000);
    assert_eq!((way, left), (2, 1000));
    assert_eq!(lock.load(Ordering::Relaxed), want);
}

#[test]
fn a_held_lock_spins_out_to_the_slow_wait_unwritten() {
    let (_map, stub) = critical_stub();
    let held = (9u64 << 32) | 1;
    let lock = AtomicU64::new(held);
    for count in [0, 1, 1000, CRITICAL_SPIN_CAP, 100_000] {
        assert_eq!(spin(stub, &lock, (7 << 32) | 1, count), (1, 0), "count {count}");
        assert_eq!(lock.load(Ordering::Relaxed), held);
    }
}

#[test]
fn a_lock_freed_while_spinning_is_taken() {
    let (_map, stub) = critical_stub();
    let held = (9u64 << 32) | 1;
    let want = (7u64 << 32) | 1;
    let lock = Arc::new(AtomicU64::new(held));
    // Prove a single `spin` call observes the lock held (`left < CRITICAL_SPIN_CAP`), retries
    // inside the stub, and acquires it before falling back to the slow path (`way == 2`).
    let mut observed_retry_acquire = false;
    for attempt in 0..256u32 {
        lock.store(held, Ordering::Release);
        let ready = Arc::new(std::sync::Barrier::new(2));
        let freeing = {
            let lock = lock.clone();
            let ready = ready.clone();
            // Vary the pre-release delay slightly so the release lands inside the stub's spin
            // window even under different CPU speeds.
            let delay_spins = (attempt % 16) * 32 + 16;
            std::thread::spawn(move || {
                ready.wait();
                for _ in 0..delay_spins {
                    std::hint::spin_loop();
                }
                lock.store(CS_FREE, Ordering::Release);
            })
        };
        ready.wait();
        let (way, left) = spin(stub, &lock, want, CRITICAL_SPIN_CAP);
        freeing.join().unwrap();
        if way == 2 && left < CRITICAL_SPIN_CAP {
            assert_eq!(lock.load(Ordering::Relaxed), want);
            observed_retry_acquire = true;
            break;
        }
    }
    assert!(
        observed_retry_acquire,
        "spin stub never acquired after observing a held lock within a single call"
    );
}

#[test]
fn the_paused_pop_branches_as_designed() {
    let old = decode(MPMC_POP_AT, &MPMC_POP);
    let new = decode(MPMC_POP_AT, &MPMC_POP_PAUSED);
    let start = |code: &[Instruction]| code.iter().map(|i| i.ip() as usize).collect::<Vec<_>>();
    let old_starts = start(&old);
    let new_starts = start(&new);
    // Up to the first `ret` the two are the same instructions, but for where the lost exchange goes.
    assert_eq!(MPMC_POP[..0x27], MPMC_POP_PAUSED[..0x27]);
    assert_eq!(MPMC_POP[0x28..0x3C], MPMC_POP_PAUSED[0x28..0x3C]);
    for ins in &new {
        if ins.is_jcc_short_or_near() || ins.is_jmp_short_or_near() {
            assert!(new_starts.contains(&(ins.near_branch_target() as usize)), "{:#x}", ins.ip());
        }
    }
    let at = |off: usize| MPMC_POP_AT + off;
    let target = |code: &[Instruction], from: usize| code.iter().find(|i| i.ip() as usize == from).unwrap().near_branch_target() as usize;
    assert_eq!((target(&old, at(0x26)), target(&new, at(0x26))), (at(0x03), at(0x42)));
    assert_eq!((target(&new, at(0x42) + 2), target(&new, at(0x3E) + 2)), (at(0x03), at(0x00)));
    assert_eq!(new.iter().filter(|i| i.mnemonic() == Mnemonic::Pause).count(), 2);
    assert!(old_starts.contains(&at(0x3C)) && new_starts.contains(&at(0x46)));
}

/// A 2048-slot queue as the title lays it out: dequeue position at +4, sequences from +8,
/// items from +0x2008.
struct Queue(Box<[u64]>);

impl Queue {
    fn new() -> Self {
        let q = Self(vec![0u64; 0x2008 / 8 + 2048].into_boxed_slice());
        for i in 0..2048 {
            q.seq(i).store(i as u32, Ordering::Relaxed);
        }
        q
    }

    fn word(&self, at: usize) -> &AtomicU32 {
        // SAFETY: inside the queue, four-byte aligned.
        unsafe { AtomicU32::from_ptr((self.0.as_ptr() as *mut u8).add(at).cast()) }
    }

    fn seq(&self, i: usize) -> &AtomicU32 {
        self.word(8 + i * 4)
    }

    fn push(&self, pos: u32, item: u64) {
        let i = (pos & 0x7FF) as usize;
        // SAFETY: inside the queue; only this producer writes the slot until it is published.
        unsafe { (self.0.as_ptr() as *mut u8).add(0x2008 + i * 8).cast::<u64>().write(item) };
        self.seq(i).store(pos + 1, Ordering::Release);
    }

    fn addr(&self) -> usize {
        self.0.as_ptr() as usize
    }
}

#[test]
fn the_paused_pop_returns_what_the_original_does() {
    let pops = code(&[(0, &MPMC_POP), (0x100, &MPMC_POP_PAUSED)]);
    // SAFETY: the pop's Win64 signature, over queues laid out as the title's.
    let [old, new] = [0, 0x100].map(|at| unsafe { std::mem::transmute::<usize, extern "win64" fn(usize) -> u64>(pops.addr() + at) });
    let (a, b) = (Queue::new(), Queue::new());
    assert_eq!((old(a.addr()), new(b.addr())), (0, 0), "empty");
    let mut pos = 0;
    for round in 0..3000u64 {
        for _ in 0..(round % 5) {
            a.push(pos, round * 31 + 1);
            b.push(pos, round * 31 + 1);
            pos += 1;
        }
        for _ in 0..(round % 3 + 1) {
            assert_eq!(old(a.addr()), new(b.addr()), "round {round}");
        }
    }
    assert_eq!(a.word(4).load(Ordering::Relaxed), b.word(4).load(Ordering::Relaxed));
}

#[test]
fn concurrent_paused_pops_take_every_item_once() {
    let pops = code(&[(0, &MPMC_POP_PAUSED)]);
    let pop = pops.addr();
    let queue = Arc::new(Queue::new());
    for pos in 0..2000 {
        queue.push(pos, u64::from(pos) + 1);
    }
    let takers: Vec<_> = (0..4)
        .map(|_| {
            let queue = queue.clone();
            std::thread::spawn(move || {
                // SAFETY: as above.
                let pop = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize) -> u64>(pop) };
                std::iter::from_fn(|| Some(pop(queue.addr())).filter(|&i| i != 0)).collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all: Vec<u64> = takers.into_iter().flat_map(|t| t.join().unwrap()).collect();
    all.sort_unstable();
    assert_eq!(all, (1..=2000).collect::<Vec<_>>());
}

fn lcm_exact(table: u64, caller: u64) -> u64 {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    table.wrapping_mul(caller) / gcd(table, caller)
}

#[test]
fn the_lcm_is_the_titles_without_a_div() {
    let aligns = [1u64, 2, 4, 8, 16, 0x20, 0x30, 0x40, 0x60, 0x80, 0xC0, 0x100, 0x1000, 3, 5, 7, 12, 1 << 40, 1 << 57];
    for &t in &aligns {
        for &c in &aligns {
            // An LCM that wraps to zero goes to the original, which divides by it as it always did.
            assert_eq!(lcm(t, c), Some(lcm_exact(t, c)).filter(|&l| l != 0), "lcm({t:#x}, {c:#x})");
        }
        assert_eq!(lcm(t, 0), None);
        assert_eq!(lcm(0, t), None);
    }
}

#[test]
fn alignment_matches_the_titles_leaves() {
    let up = |off: u64, delta: u64, a: u64| {
        let r9 = delta.wrapping_add(off);
        if r9.is_multiple_of(a) { off } else { a.wrapping_add(off).wrapping_sub(1).wrapping_sub(a.wrapping_add(r9).wrapping_sub(1) % a) }
    };
    for a in [0x10u64, 0x30, 0x60, 0x100, 7] {
        for off in (0..5000u64).step_by(37) {
            for delta in [0u64, 0x10, 0x18, 0x7FFF_0040, u64::MAX - 0x20] {
                assert_eq!(align_up(off, delta, a), up(off, delta, a));
                assert_eq!(align_down(off, delta, a), off.wrapping_sub(delta.wrapping_add(off) % a));
                assert_eq!(delta.wrapping_add(align_up(off, delta, a)) % a, 0);
            }
        }
    }
}

#[test]
fn the_bump_places_both_ways_until_they_meet() {
    let state = AtomicU64::new(0x1000u64 << 32);
    assert_eq!(bump(&state, 0x10, false, 0, 0x10), Some(0));
    assert_eq!(bump(&state, 0x10, false, 0, 0x100), Some(0x100));
    assert_eq!(state.load(Ordering::Relaxed), (0x1000 << 32) | 0x110);
    assert_eq!(bump(&state, 0x40, true, 0, 0x10), Some(0xF80));
    assert_eq!(state.load(Ordering::Relaxed), (0xF80 << 32) | 0x110);
    assert_eq!(bump(&state, 0x2000, false, 0, 0x10), None);
    assert_eq!(bump(&state, 0x2000, true, 0, 0x10), None);
    assert_eq!(state.load(Ordering::Relaxed), (0xF80 << 32) | 0x110, "a refusal writes nothing");

    // Signed-32-bit boundary and overflow cases must fall back without touching either half.
    let fresh = AtomicU64::new(0x1000u64 << 32);
    for size in [0x7FFF_FFFFu32, 0x8000_0000, 0xFFFF_FFF0, u32::MAX] {
        assert_eq!(bump(&fresh, size, false, 0, 0x10), None, "forward size {size:#x}");
        assert_eq!(bump(&fresh, size, true, 0, 0x10), None, "reverse size {size:#x}");
        assert_eq!(fresh.load(Ordering::Relaxed), 0x1000u64 << 32, "both halves unchanged for {size:#x}");
    }
    // Near i32::MAX where `placed + size` would cross into negative i32.
    let near_max = AtomicU64::new((0x7FFF_FF00u64 << 32) | 0x7FFF_FE00);
    assert_eq!(bump(&near_max, 0x200, false, 0, 0x10), None);
    assert_eq!(bump(&near_max, 0x200, true, 0, 0x10), None);
    assert_eq!(near_max.load(Ordering::Relaxed), (0x7FFF_FF00u64 << 32) | 0x7FFF_FE00);
}

#[test]
fn concurrent_bumps_never_overlap() {
    let state = Arc::new(AtomicU64::new(0x10_0000u64 << 32));
    let threads: Vec<_> = (0..4)
        .map(|n| {
            let state = state.clone();
            std::thread::spawn(move || {
                (0..2000).filter_map(|_| bump(&state, 0x30, n % 2 == 1, 0, 0x10).map(|at| (at, n % 2 == 1))).collect::<Vec<_>>()
            })
        })
        .collect();
    let mut all: Vec<_> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
    all.sort_unstable();
    for pair in all.windows(2) {
        assert!(pair[0].0 + 0x30 <= pair[1].0, "{pair:x?} overlap");
    }
    assert_eq!(all.len(), 8000);
}

#[test]
fn the_frame_heap_reads_the_tables_it_was_written_for() {
    for (at, lea, to) in FRAMEHEAP_LEAS {
        assert_eq!(lea_target(at, &lea), to);
    }
    let entry = decode(FRAMEHEAP_AT, &FRAMEHEAP_ENTRY);
    assert_eq!(entry.len(), 9);
    assert!(entry.iter().all(|i| !i.is_ip_rel_memory_operand()));
}

#[test]
fn a_differing_site_is_left_alone() {
    let size = CRITICAL_ACQUIRED + 16;
    let mut image = Mapping::anonymous(MPMC_POP_AT + 80, Access::ReadWrite).unwrap();
    let bytes = image.as_mut_slice().unwrap();
    bytes[CRITICAL_SPIN_AT..CRITICAL_SPIN_AT + 33].copy_from_slice(&CRITICAL_SPIN);
    bytes[CRITICAL_SLOW..CRITICAL_SLOW + 13].copy_from_slice(&CRITICAL_SLOW_HEAD);
    bytes[MPMC_POP_AT..MPMC_POP_AT + 80].copy_from_slice(&MPMC_POP);
    bytes[MPMC_POP_AT + 79] = 0x90;
    let base = image.addr();
    // SAFETY: a mapping of our own laid out as the image; nothing runs it.
    unsafe {
        assert_eq!(critical_lock(base, size), Outcome::Differs, "the count store is missing");
        assert_eq!(mpmc_pop(base, MPMC_POP_AT + 80), Outcome::Differs);
        assert_eq!(frameheap::install(base, MPMC_POP_AT + 80), Outcome::Differs);
    }
    let bytes = image.as_slice().unwrap();
    assert_eq!(bytes[CRITICAL_SPIN_AT..CRITICAL_SPIN_AT + 33], CRITICAL_SPIN);
    assert_eq!(bytes[MPMC_POP_AT..MPMC_POP_AT + 79], MPMC_POP[..79]);
}

#[test]
fn the_pop_goes_in_over_its_own_bytes_only() {
    let size = MPMC_POP_AT + 96;
    let mut image = Mapping::anonymous(size, Access::ReadWrite).unwrap();
    let bytes = image.as_mut_slice().unwrap();
    bytes[MPMC_POP_AT..MPMC_POP_AT + 80].copy_from_slice(&MPMC_POP);
    bytes[MPMC_POP_AT + 80..size].fill(0x48);
    let base = image.addr();
    // SAFETY: as above.
    unsafe {
        assert_eq!(mpmc_pop(base, size), Outcome::Placed);
        assert_eq!(mpmc_pop(base, size), Outcome::Differs, "never twice");
    }
    let bytes = image.as_slice().unwrap();
    assert_eq!(bytes[MPMC_POP_AT..MPMC_POP_AT + 80], MPMC_POP_PAUSED);
    assert!(bytes[MPMC_POP_AT + 80..size].iter().all(|&b| b == 0x48));
}
