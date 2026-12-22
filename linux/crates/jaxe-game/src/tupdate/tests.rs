use super::*;

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};
use jaxe_linux::mem::{Access, Mapping};

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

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

/// The instruction a short or near branch at `from` lands on, checked to start an instruction.
fn lands_on(all: &[Instruction], from: usize) -> Instruction {
    let branch = all.iter().find(|i| i.ip() == from as u64).expect("a branch there");
    let target = branch.near_branch_target();
    *all.iter().find(|i| i.ip() == target).unwrap_or_else(|| panic!("{target:#x} is mid-instruction"))
}

#[test]
fn the_compared_bytes_are_the_hashed_ones() {
    assert_eq!(hash(&STREAM_BIT_ORIGINAL), STREAM_BIT_BLAKE3);
    assert_eq!(hash(&STREAM_BIT_TESTED), STREAM_BIT_TESTED_BLAKE3);
    assert_eq!(hash(&BODY), BODY_BLAKE3);
    assert_eq!(BODY[RECORD..RECORD + RECORD_ORIGINAL.len()], RECORD_ORIGINAL);
    assert_eq!(BODY[ABSENT..ABSENT + ABSENT_ORIGINAL.len()], ABSENT_ORIGINAL);
}

#[test]
fn the_tested_leaf_branches_where_the_original_does() {
    let at = STREAM_BIT.at;
    let old = decode(at, &STREAM_BIT_ORIGINAL);
    let new = decode(at, &STREAM_BIT_TESTED);
    // `je whole` reaches `mov rax, [rcx+0x7678]` in both.
    for code in [&old, &new] {
        let whole = lands_on(code, at + 12);
        assert_eq!(whole.mnemonic(), Mnemonic::Mov);
        assert_eq!(whole.memory_displacement64(), 0x7678);
    }
    let rets = |code: &[Instruction]| code.iter().filter(|i| i.mnemonic() == Mnemonic::Ret).count();
    assert_eq!((rets(&old), rets(&new)), (2, 2));
    // The `lock or` is reached only through `test` and a `jne` over it to the first `ret`.
    let test = new.iter().position(|i| i.mnemonic() == Mnemonic::Test && i.op0_kind() == iced_x86::OpKind::Memory).unwrap();
    assert_eq!(new[test + 1].mnemonic(), Mnemonic::Jne);
    assert!(new[test + 2].has_lock_prefix() && new[test + 2].mnemonic() == Mnemonic::Or);
    assert_eq!(lands_on(&new, new[test + 1].ip() as usize).mnemonic(), Mnemonic::Ret);
}

#[test]
fn the_prefetched_loop_keeps_both_ways_into_the_record() {
    let old = decode(BODY_AT, &BODY);
    let body = prefetched();
    let new = decode(BODY_AT, &body);
    // The instructions before and after the block are the same ones at the same addresses.
    let outside = |code: &[Instruction]| {
        code.iter()
            .filter(|i| !(BODY_AT + RECORD..BODY_AT + RECORD + 24).contains(&(i.ip() as usize)))
            .map(|i| (i.ip(), i.len()))
            .collect::<Vec<_>>()
    };
    assert_eq!(outside(&old), outside(&new));
    assert_eq!(body[..RECORD], BODY[..RECORD]);
    assert_eq!(body[RECORD + 24..ABSENT], BODY[RECORD + 24..ABSENT]);
    // `je absent` reaches the absent path, and its `jmp` back lands on `mov rcx, [rdx+0x28]`.
    for code in [&old, &new] {
        let je = code.iter().find(|i| i.mnemonic() == Mnemonic::Je && i.near_branch_target() == (BODY_AT + ABSENT) as u64);
        assert!(je.is_some(), "a je to the absent path");
        let back = lands_on(code, BODY_AT + ABSENT + 2);
        assert_eq!((back.mnemonic(), back.memory_displacement64()), (Mnemonic::Mov, 0x28));
    }
    assert!(new.iter().any(|i| i.mnemonic() == Mnemonic::Prefetcht0 && i.memory_displacement64() == 0x40));
    // Nothing outside the block branches into it but at its start.
    for ins in &old {
        let target = ins.near_branch_target() as usize;
        if (BODY_AT + RECORD + 1..BODY_AT + RECORD + 24).contains(&target) {
            assert_eq!(ins.ip() as usize, BODY_AT + ABSENT + 2, "{:#x} branches into the block", ins.ip());
        }
    }
}

/// Runs one copy of the leaf on a synthetic streaming state: `slots` (503 entries 0xA0 apart from
/// +0x58) all point at `bits`, and +0x7678 (slot 189) holds it for the whole-entity path.
struct Leaf {
    code: Mapping,
    state: Mapping,
    bits: Mapping,
}

impl Leaf {
    fn new(code: &[u8]) -> Self {
        let mut text = Mapping::anonymous(code.len(), Access::ReadWrite).unwrap();
        text.as_mut_slice().unwrap()[..code.len()].copy_from_slice(code);
        text.protect(0..code.len(), Access::ReadExecute).unwrap();
        let mut state = Mapping::anonymous(503 * 0xA0 + 0x60, Access::ReadWrite).unwrap();
        let bits = Mapping::anonymous(0x10_5000, Access::ReadWrite).unwrap();
        let words = state.as_mut_slice().unwrap();
        for slot in 0..503 {
            let at = slot * 0xA0 + 0x58;
            words[at..at + 8].copy_from_slice(&(bits.addr() as u64).to_le_bytes());
        }
        Self { code: text, state, bits }
    }

    fn mark(&self, index: u32) {
        // SAFETY: the leaf's Win64 signature (entity table, index), over mappings sized for
        // every index this test passes.
        let leaf = unsafe { std::mem::transmute::<usize, extern "win64" fn(usize, u32)>(self.code.addr()) };
        leaf(self.state.addr(), index);
    }

    fn bits(&self) -> &[u8] {
        self.bits.as_slice().unwrap()
    }
}

const INDICES: [u32; 12] = [
    0, 1, 31, 32, 502, 503, 503 * 32, 0x00ab_cdef, 0x0fff_fffe, 0x0fff_ffff, 0xffff_ffff, 0x1234_5678,
];

#[test]
fn the_tested_leaf_sets_the_bits_the_original_does() {
    let old = Leaf::new(&STREAM_BIT_ORIGINAL);
    let new = Leaf::new(&STREAM_BIT_TESTED);
    for (n, index) in INDICES.into_iter().chain((0..4000).map(|i| i * 65_537)).enumerate() {
        old.mark(index);
        new.mark(index);
        if n % 97 == 0 || n < INDICES.len() {
            assert!(old.bits() == new.bits(), "the bits differ after index {index:#x}");
        }
        // Marked twice, nothing changes.
        new.mark(index);
    }
    assert!(old.bits() == new.bits());
    assert!(old.bits().iter().any(|&b| b != 0));
}

#[test]
fn a_bit_already_set_is_never_written() {
    let mut new = Leaf::new(&STREAM_BIT_TESTED);
    let len = new.bits.as_slice().unwrap().len();
    new.bits.as_mut_slice().unwrap().fill(0xff);
    new.bits.protect(0..len, Access::Read).unwrap();
    // A write to the read-only bits would fault; the whole-entity path (0x0FFFFFFF) always writes.
    for index in INDICES.into_iter().filter(|&i| i & 0x0fff_ffff != 0x0fff_ffff) {
        new.mark(index);
    }
}

fn image(len: usize) -> Mapping {
    Mapping::anonymous(len, Access::ReadWrite).unwrap()
}

#[test]
fn both_go_in_over_the_retail_bytes_and_nowhere_else() {
    let size = BODY_AT + BODY.len();
    let mut map = image(size);
    let bytes = map.as_mut_slice().unwrap();
    bytes[STREAM_BIT.at..STREAM_BIT.at + 96].copy_from_slice(&STREAM_BIT_ORIGINAL);
    bytes[BODY_AT..BODY_AT + BODY.len()].copy_from_slice(&BODY);
    let base = map.addr();
    // SAFETY: a mapping of our own laid out as the image; nothing runs it.
    unsafe {
        assert_eq!(rewrite(base, size, &STREAM_BIT, STREAM_BIT_BLAKE3, &STREAM_BIT_TESTED), Patched::Done);
        assert_eq!(rewrite(base, size, &PREFETCH, BODY_BLAKE3, &prefetched()), Patched::Done);
        // Again: the bytes are no longer the retail ones, so nothing is written twice.
        assert_eq!(rewrite(base, size, &STREAM_BIT, STREAM_BIT_BLAKE3, &STREAM_BIT_TESTED), Patched::Differs);
        assert_eq!(rewrite(base, size, &PREFETCH, BODY_BLAKE3, &prefetched()), Patched::Differs);
    }
    let bytes = map.as_slice().unwrap();
    assert_eq!(bytes[STREAM_BIT.at..STREAM_BIT.at + 96], STREAM_BIT_TESTED);
    assert_eq!(bytes[BODY_AT..BODY_AT + BODY.len()], prefetched());
}

#[test]
fn one_byte_off_or_a_short_image_leaves_the_title_alone() {
    let size = STREAM_BIT.at + 96;
    let mut map = image(size);
    let bytes = map.as_mut_slice().unwrap();
    bytes[STREAM_BIT.at..size].copy_from_slice(&STREAM_BIT_ORIGINAL);
    bytes[STREAM_BIT.at + 70] ^= 1;
    let base = map.addr();
    // SAFETY: as above.
    unsafe {
        assert_eq!(rewrite(base, size, &STREAM_BIT, STREAM_BIT_BLAKE3, &STREAM_BIT_TESTED), Patched::Differs);
        assert!(matches!(rewrite(base, size - 1, &STREAM_BIT, STREAM_BIT_BLAKE3, &STREAM_BIT_TESTED), Patched::Failed(_)));
    }
    let mut expected = STREAM_BIT_ORIGINAL;
    expected[70] ^= 1;
    assert_eq!(map.as_slice().unwrap()[STREAM_BIT.at..size], expected);
}
