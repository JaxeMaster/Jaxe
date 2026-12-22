use std::collections::HashMap;

use crate::gfx10::exec::Program;
use crate::harness::asm::{Arg, Mods, assemble, program};

use super::{Words, checked, console, eval_spirv_lane0_traced, v_mov};

const OUT: u64 = 0x2000_0000;
const DST: u8 = 8;

fn body(name: &str, srcs: &[Arg], v: [u32; 3], mods: Mods) -> Vec<Vec<u32>> {
    vec![v_mov(2, v[0]), v_mov(3, v[1]), v_mov(DST, v[2]), assemble(name, Some(Arg::V(DST)), srcs, mods).unwrap()]
}

fn interpreted(body: &[Vec<u32>]) -> u32 {
    console(&Program::new(&program(body), false).unwrap(), &mut Words(&[]), |_| {}).v[usize::from(DST)][0]
}

fn translated(body: &[Vec<u32>]) -> u32 {
    let mut words = body.to_vec();
    words.push(v_mov(0, OUT as u32));
    words.push(v_mov(1, 0));
    // global_store_dword v[0:1], v(DST), off
    words.push(vec![0xDC70_8000, 0x007D_0000 | u32::from(DST) << 8]);
    let options = super::single_wave32();
    let compiled = checked(&program(&words), &options);
    let mut mem = HashMap::from([(OUT, 0xdead_beef)]);
    let undefined = eval_spirv_lane0_traced(&compiled.words, &mut mem);
    assert!(!(0..4).any(|b| undefined.contains(&(OUT + b))), "the result is the host's to pick");
    mem[&OUT]
}

#[test]
fn a_packed_integer_op_reads_a_float_inline_constant_as_its_f32_word() {
    let mods = Mods { opsel: 0b01, opsel_hi: 0b10, ..Mods::default() };
    for (name, code, data, want) in [
        // GFX1036.
        ("v_pk_add_u16", 242, 0x4368_9233, 0x4368_d1b3),
        ("v_pk_lshrrev_b16", 136, 0x4368_9233, 0x0043_9233),
        ("v_pk_lshrrev_b16", 200, 0x4368_9233, 0x0043_0001),
    ] {
        let body = body(name, &[Arg::Code(code), Arg::V(2)], [data, 0, 0], mods);
        assert_eq!((interpreted(&body), translated(&body)), (want, want), "{name}, inline code {code}");
    }
    // The f16 ops take the half encoding; the evaluator has no f16 arithmetic.
    for (name, code, data, want) in [("v_pk_add_f16", 242, 0x4000_3800, 0x4200_3800), ("v_pk_mul_f16", 243, 0x3800_bc00, 0xb800_8000)] {
        let body = body(name, &[Arg::Code(code), Arg::V(2)], [data, 0, 0], mods);
        assert_eq!(interpreted(&body), want, "{name}, inline code {code}");
    }
}

#[test]
fn dot2_f32_f16_applies_its_vop3p_modifiers() {
    let (a, b, acc) = (0x4200_4000, 0x4700_4500, 100f32.to_bits());
    let natural = Mods { opsel_hi: 0b11, ..Mods::default() };
    let registers = [Arg::V(2), Arg::V(3), Arg::V(DST)];
    for (mods, want) in [
        (natural, 131.0f32),
        (Mods { opsel: 0b01, ..natural }, 136.0),
        (Mods { opsel_hi: 0b01, ..natural }, 125.0),
        (Mods { neg: 0b001, ..natural }, 111.0),
        // VOP3P's neg_hi sits where VOP3 has abs.
        (Mods { abs: 0b010, ..natural }, 89.0),
        (Mods { neg: 0b100, ..natural }, -69.0),
        (Mods { clamp: true, ..natural }, 1.0),
    ] {
        let body = body("v_dot2_f32_f16", &registers, [a, b, acc], mods);
        assert_eq!(f32::from_bits(translated(&body)), want, "{mods:?}");
    }
    // 1.0 is the half 3c00 with a zero high half.
    let inline = body("v_dot2_f32_f16", &[Arg::Code(242), Arg::V(3), Arg::V(DST)], [a, b, acc], natural);
    assert_eq!(f32::from_bits(translated(&inline)), 105.0);
    let accumulating = body("v_dot2c_f32_f16", &registers[..2], [a, b, acc], Mods::default());
    assert_eq!(f32::from_bits(translated(&accumulating)), 131.0);
}
