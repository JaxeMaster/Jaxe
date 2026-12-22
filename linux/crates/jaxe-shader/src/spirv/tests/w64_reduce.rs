use std::collections::HashMap;

use crate::gfx10::exec::{EXEC, Program};
use crate::harness::asm::Arg;

use super::super::{ShaderOptions, Target, Wave64, translate_gfx10_to_spirv};
use super::{S_ENDPGM, Words, asm, console, s_mov, simt, store_by_lane, v_mov, words_to_bytes};

const OUT: u64 = 0x2000_0000;


const FOLD: u64 = OUT + 0x400;

#[derive(Clone, Copy)]
enum Op {
    Or,
    Add,
}

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Or => "v_or_b32",
            Op::Add => "v_add_nc_u32",
        }
    }

    fn vop2(self) -> u32 {
        match self {
            Op::Or => 0x1C,
            Op::Add => 0x25,
        }
    }
}

fn or_butterfly(value: &[Vec<u32>]) -> Vec<u8> {
    butterfly(Op::Or, value, &[], false)
}

fn butterfly(op: Op, value: &[Vec<u32>], before_saveexec: &[Vec<u32>], store_fold: bool) -> Vec<u8> {
    let dpp = |ctrl: u32| [(op.vop2() << 25) | (10 << 17) | (10 << 9) | 0xFA, 0xFF00_0000 | (1 << 18) | (ctrl << 8) | 10];
    let mut words: Vec<u32> = value.concat();
    words.extend(before_saveexec.concat());
    words.extend(asm("s_or_saveexec_b64", Some(Arg::S(16)), &[Arg::Code(193)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(10)), &[Arg::Code(128), Arg::V(1), Arg::S(16)]));
    for ctrl in [0xB1, 0x4E, 0x141, 0x140] {
        words.extend(dpp(ctrl));
    }
    words.extend([0xD778_0000 | 11, (0x80 << 18) | (0x80 << 9) | (256 + 10)]);
    words.extend(asm(op.name(), Some(Arg::V(10)), &[Arg::V(11), Arg::V(10)]));
    words.extend(asm("v_readlane_b32", Some(Arg::S(9)), &[Arg::V(10), Arg::Code(128)]));
    words.extend(asm(op.name(), Some(Arg::V(10)), &[Arg::S(9), Arg::V(10)]));
    words.extend(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::S(16)]));
    words.extend(asm("v_readlane_b32", Some(Arg::S(9)), &[Arg::V(10), Arg::Code(128 + 63)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(2)), &[Arg::S(9)]));
    words.extend(store_by_lane(4, 2, OUT));
    if store_fold {
        words.extend([0xDC70_8000 | (FOLD - OUT) as u32, 0x007D_0000 | (10 << 8) | 4]);
    }
    words.push(S_ENDPGM);
    words_to_bytes(&words)
}

fn on_the_console(code: &[u8], exec: u64, v0: impl Fn(usize) -> u32) -> Vec<u32> {
    console_wave(code, exec, v0).0
}

fn console_wave(code: &[u8], exec: u64, v0: impl Fn(usize) -> u32) -> (Vec<u32>, Vec<u32>) {
    let end = console(&Program::new(code, true).unwrap(), &mut Words(&[]), |w| {
        (w.s[usize::from(EXEC)], w.s[usize::from(EXEC) + 1]) = (exec as u32, (exec >> 32) as u32);
        w.v[0] = std::array::from_fn(v0);
    });
    (end.v[2].to_vec(), end.v[10].to_vec())
}

fn on_paired_subgroups(code: &[u8], threads: u32) -> Vec<u32> {
    let mem = paired_memory(code, threads);
    (0..u64::from(threads)).map(|thread| mem[&(OUT + 4 * thread)]).collect()
}

fn paired_stores(code: &[u8], at: u64) -> Vec<Option<u32>> {
    let mem = paired_memory(code, 64);
    (0..64u64).map(|thread| mem.get(&(at + 4 * thread)).copied()).collect()
}

fn paired_memory(code: &[u8], threads: u32) -> HashMap<u64, u32> {
    let opts = ShaderOptions {
        vgprs: 16,
        user_sgpr_count: 4,
        workgroup_size: [threads, 1, 1],
        target: Target { wave64: Wave64::Paired, ..Target::default() },
        ..ShaderOptions::default()
    };
    assert_eq!(super::super::uniform_w64_census(code, &opts).1.path, "", "the no_coop_barrier path, as da0b62e3 takes");
    let compiled = translate_gfx10_to_spirv(code, &opts).unwrap();
    let mut mem = HashMap::new();
    simt::run_workgroup(&compiled.words, threads.div_ceil(64) as usize * 64, &mut mem);
    mem
}

fn stored(values: &[u32], exec: u64) -> Vec<Option<u32>> {
    values.iter().enumerate().map(|(lane, &v)| (exec >> lane & 1 != 0).then_some(v)).collect()
}

#[test]
fn paired_w64_or_butterfly_reads_the_whole_waves_or_in_both_halves() {
    let code = or_butterfly(&[
        asm("v_lshrrev_b32", Some(Arg::V(1)), &[Arg::Code(133), Arg::V(0)]),
        asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Code(129), Arg::V(1)]),
    ]);
    assert_eq!(on_the_console(&code, u64::MAX, |lane| lane as u32), vec![3; 64], "the console's code");
    assert_eq!(on_paired_subgroups(&code, 64), vec![3; 64], "our SPIR-V on two 32-lane subgroups");
}

#[test]
fn paired_w64_or_butterfly_in_a_96_thread_group_leaves_out_the_missing_half() {
    let code = or_butterfly(&[
        asm("v_lshrrev_b32", Some(Arg::V(1)), &[Arg::Code(133), Arg::V(0)]),
        asm("v_lshlrev_b32", Some(Arg::V(1)), &[Arg::V(1), Arg::Code(129)]),
    ]);
    let mut console = on_the_console(&code, u64::MAX, |lane| lane as u32);
    let second = on_the_console(&code, u64::from(u32::MAX), |lane| if lane < 32 { 64 + lane as u32 } else { 0xDEAD_BEEF });
    console.extend(&second[..32]);
    assert_eq!(console[..64], [3; 64], "the console's first wave");
    assert_eq!(console[64..], [4; 32], "the console's second wave");
    assert_eq!(on_paired_subgroups(&code, 96), console, "our SPIR-V on 32-lane subgroups");
}

#[test]
fn nvidia_w64_add_butterfly_keeps_each_halfs_fold_and_reads_the_whole_waves_sum() {
    let value = [
        asm("v_lshrrev_b32", Some(Arg::V(1)), &[Arg::Code(133), Arg::V(0)]),
        asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Code(129), Arg::V(1)]),
    ];
    let code = butterfly(Op::Add, &value, &[], true);
    let (sum, fold) = console_wave(&code, u64::MAX, |lane| lane as u32);
    assert_eq!(sum, vec![96; 64], "the console's v2");
    assert_eq!(fold[..32], [64; 32], "the console's v10, low half");
    assert_eq!(fold[32..], [96; 32], "the console's v10, high half");
    assert_eq!(paired_stores(&code, OUT), stored(&sum, u64::MAX), "our v2");
    assert_eq!(paired_stores(&code, FOLD), stored(&fold, u64::MAX), "our v10");
}

#[test]
fn paired_w64_masked_min_reads_the_high_halfs_min_then_the_whole_waves() {
    let live: u64 = 0x0000_FFFF_FFFF_0000;
    let mut words = [
        s_mov(64, live as u32),
        s_mov(65, (live >> 32) as u32),
        asm("v_sub_nc_u32", Some(Arg::V(1)), &[Arg::Lit(100), Arg::V(0)]),
    ]
    .concat();
    words.extend([
        0xbe8a_25c1, 0x878c_0a40,
        0xd501_0005, 0x0032_02c1,
        0x260a_0ae9, 0xde54_c105,
        0x260a_0ae9, 0x9360_1205,
        0x260a_0ae9, 0x0009_2405,
        0x260a_0afa, 0xff09_4005,
        0xd778_0006, 0x0201_0105,
        0x260a_0b06,
        0xd760_000c, 0x0001_4105,
        0x260a_0a0c,
        0xd760_004d, 0x0001_0105,
        0xbefe_040a,
    ]);
    words.extend(
        [
            asm("v_mov_b32", Some(Arg::V(2)), &[Arg::S(77)]),
            asm("v_mov_b32", Some(Arg::V(10)), &[Arg::S(12)]),
            asm("v_lshlrev_b32", Some(Arg::V(4)), &[Arg::Code(130), Arg::V(0)]),
            asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(OUT as u32), Arg::V(4)]),
            v_mov(5, (OUT >> 32) as u32),
        ]
        .concat(),
    );
    words.extend([0xDC70_8000, 0x007D_0000 | (2 << 8) | 4]);
    words.extend([0xDC70_8000 | (FOLD - OUT) as u32, 0x007D_0000 | (10 << 8) | 4]);
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    let (whole, high) = console_wave(&code, u64::MAX, |lane| lane as u32);
    assert_eq!(whole, vec![53; 64], "the console's s77: lane 47 holds the lowest live value");
    assert_eq!(high, vec![53; 64], "the console's s12: the high half's min, not the low half's 69");
    assert_eq!(paired_stores(&code, OUT), stored(&whole, u64::MAX), "our s77");
    assert_eq!(paired_stores(&code, FOLD), stored(&high, u64::MAX), "our s12");
}

#[test]
fn nvidia_w64_add_butterfly_counts_only_the_lanes_on_before_the_saveexec() {
    let value = [
        asm("v_lshrrev_b32", Some(Arg::V(1)), &[Arg::Code(133), Arg::V(0)]),
        asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Code(129), Arg::V(1)]),
    ];
    let exec: u64 = 0x0000_FFFF_FFFF_0000;
    let partial = [
        s_mov(126, exec as u32),
        s_mov(127, (exec >> 32) as u32),
    ];
    let code = butterfly(Op::Add, &value, &partial, true);
    let (sum, fold) = console_wave(&code, u64::MAX, |lane| lane as u32);
    assert_eq!(stored(&sum, exec), stored(&[48; 64], exec), "the console's v2: 16 ones and 16 twos");
    assert_eq!(paired_stores(&code, OUT), stored(&sum, exec), "our v2");
    assert_eq!(paired_stores(&code, FOLD), stored(&fold, exec), "our v10");
}

