use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::process::{Command, Stdio};

use crate::gfx10::exec::{EXEC, Host, Machine, Program, Wave};
use crate::harness::asm::{Arg, Mods, assemble, program};
use crate::harness::Mode;

use super::ops::*;
use super::{HostGfx, MeshTopology, ShaderOptions, ShaderStage, Target, translate_gfx10_to_spirv};

const S_ENDPGM: u32 = 0xBF81_0000;

fn single_wave32() -> ShaderOptions {
    ShaderOptions { wave64: false, workgroup_size: [32, 1, 1], ..ShaderOptions::default() }
}

pub(super) fn words_to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

pub(super) fn validate_spirv(bytes: &[u8], target: &str) -> Result<(), String> {
    let mut child = Command::new("spirv-val")
        .args(["--target-env", target, "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spirv-val is required for shader validation");
    let write = child.stdin.take().unwrap().write_all(bytes);
    let out = child.wait_with_output().unwrap();
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    write.map_err(|err| err.to_string())
}

#[track_caller]
pub(super) fn assert_spirv_valid(bytes: &[u8]) {
    validate_spirv(bytes, "vulkan1.3").expect("spirv-val");
}

/// `code` translated with `opts`, which `spirv-val` takes.
#[track_caller]
pub(super) fn checked(code: &[u8], opts: &ShaderOptions) -> super::CompiledShader {
    let compiled = translate_gfx10_to_spirv(code, opts).unwrap();
    assert_spirv_valid(&compiled.as_bytes());
    compiled
}

pub(super) fn instructions(words: &[u32]) -> impl Iterator<Item = &[u32]> {
    let mut rest = &words[5..];
    std::iter::from_fn(move || {
        let len = (*rest.first()? >> 16) as usize;
        assert!(len > 0 && len <= rest.len(), "malformed SPIR-V instruction");
        let (inst, tail) = rest.split_at(len);
        rest = tail;
        Some(inst)
    })
}

pub(super) fn spirv_ops(words: &[u32]) -> impl Iterator<Item = (u32, &[u32])> {
    instructions(words).map(|w| (w[0] & 0xffff, &w[1..]))
}

pub(super) fn spirv_insts(words: &[u32]) -> Vec<(u32, &[u32])> {
    spirv_ops(words).collect()
}

pub(super) fn count_op(words: &[u32], opcode: u32) -> usize {
    spirv_ops(words).filter(|&(op, _)| op == opcode).count()
}

pub(super) fn asm(name: &str, dst: Option<Arg>, src: &[Arg]) -> Vec<u32> {
    assemble(name, dst, src, Mods::default()).unwrap_or_else(|| panic!("assemble {name}"))
}

pub(super) fn v_mov(reg: u8, value: u32) -> Vec<u32> {
    asm("v_mov_b32", Some(Arg::V(reg)), &[Arg::Lit(value)])
}

pub(super) fn s_mov(reg: u8, value: u32) -> Vec<u32> {
    asm("s_mov_b32", Some(Arg::S(reg)), &[Arg::Lit(value)])
}

pub(super) fn sopp(op: u32, imm: i16) -> u32 {
    0xBF80_0000 | op << 16 | u32::from(imm as u16)
}

pub(super) fn sop1(op: u32, d: u32, s0: u32) -> u32 {
    0xBE80_0000 | d << 16 | op << 8 | s0
}

pub(super) fn sop2(op: u32, d: u32, s0: u32, s1: u32) -> u32 {
    0x8000_0000 | op << 23 | d << 16 | s1 << 8 | s0
}

pub(super) fn sopc(op: u32, s0: u32, s1: u32) -> u32 {
    0xBF00_0000 | op << 16 | s1 << 8 | s0
}

pub(super) fn vop1(op: u32, d: u32, s0: u32) -> u32 {
    0x7E00_0000 | d << 17 | op << 9 | s0
}

pub(super) fn vop2(op: u32, d: u32, s0: u32, v1: u32) -> u32 {
    op << 25 | d << 17 | v1 << 9 | s0
}

pub(super) fn vopc(op: u32, s0: u32, v1: u32) -> u32 {
    0x7C00_0000 | op << 17 | v1 << 9 | s0
}

/// `global_store_dword v[addr:addr+1], v<data>, off offset:<offset>`.
pub(super) fn global_store(addr: u8, data: u8, offset: u32) -> Vec<u32> {
    vec![0xDC70_8000 | offset, 0x007D_0000 | u32::from(data) << 8 | u32::from(addr)]
}

/// `v[reg:reg+1] = at`.
pub(super) fn address(reg: u8, at: u64) -> Vec<u32> {
    [v_mov(reg, at as u32), v_mov(reg + 1, (at >> 32) as u32)].concat()
}

/// Each lane's `v<data>` stored at `out + 4 * v0`, through `v[addr:addr+1]`.
pub(super) fn store_by_lane(addr: u8, data: u8, out: u64) -> Vec<u32> {
    let at = asm("v_lshlrev_b32", Some(Arg::V(addr)), &[Arg::Code(130), Arg::V(0)]);
    let base = asm("v_add_nc_u32", Some(Arg::V(addr)), &[Arg::Lit(out as u32), Arg::V(addr)]);
    [at, base, v_mov(addr + 1, (out >> 32) as u32), global_store(addr, data, 0)].concat()
}

/// A piece of a program: instructions, a SOPP branch (its opcode) to a label, or a label.
pub(super) enum Item {
    I(Vec<u32>),
    Br(u32, &'static str),
    L(&'static str),
}

/// `items` with each branch's offset to its label, then `s_endpgm`.
pub(super) fn link(items: &[Item]) -> Vec<u32> {
    let mut at = HashMap::new();
    let mut pc = 0;
    for item in items {
        match item {
            Item::I(w) => pc += w.len(),
            Item::Br(..) => pc += 1,
            Item::L(name) => drop(at.insert(*name, pc)),
        }
    }
    let mut words = Vec::new();
    for item in items {
        match item {
            Item::I(w) => words.extend_from_slice(w),
            Item::Br(op, to) => words.push(sopp(*op, (at[to] as i64 - words.len() as i64 - 1) as i16)),
            Item::L(_) => {}
        }
    }
    words.push(S_ENDPGM);
    words
}

/// Memory that holds the given words, reads zeros elsewhere and takes every store.
pub(super) struct Words<'a>(pub &'a [(u64, u32)]);

impl Host for Words<'_> {
    fn read(&mut self, addr: u64, out: &mut [u8]) -> bool {
        for (k, byte) in out.iter_mut().enumerate() {
            let at = addr + k as u64;
            let word = self.0.iter().find(|&&(a, _)| a == at & !3).map_or(0, |&(_, w)| w);
            *byte = (word >> (8 * (at & 3))) as u8;
        }
        true
    }
}

/// The wave the interpreter ends `program` with, every lane on and `setup` applied first.
pub(super) fn console(program: &Program, host: &mut dyn Host, setup: impl FnOnce(&mut Wave)) -> Wave {
    let mut wave = Wave::new(0);
    wave.s[usize::from(EXEC)] = u32::MAX;
    wave.s[usize::from(EXEC) + 1] = if program.wave64 { u32::MAX } else { 0 };
    setup(&mut wave);
    let mut machine = Machine::new(program, wave, host);
    machine.run().unwrap_or_else(|e| panic!("interpreter: {e}"));
    machine.wave
}

/// Each of `regs` of every one of `threads` invocations, the interpreter running whole waves over
/// `memory` with `v0` the invocation's index.
pub(super) fn console_lanes(code: &[u8], wave64: bool, threads: usize, memory: &[(u64, u32)], regs: &[usize]) -> Vec<Vec<u32>> {
    let program = Program::new(code, wave64).unwrap();
    let width = if wave64 { 64 } else { 32 };
    let mut lanes = vec![Vec::new(); regs.len()];
    for wave in 0..threads.div_ceil(width) {
        let end = console(&program, &mut Words(memory), |w| w.v[0] = std::array::from_fn(|lane| (wave * width + lane) as u32));
        for (out, &reg) in lanes.iter_mut().zip(regs) {
            out.extend_from_slice(&end.v[reg][..width]);
        }
    }
    lanes.iter_mut().for_each(|l| l.truncate(threads));
    lanes
}

/// The words a workgroup of `threads` invocations of `words` stores at `out + 4 * index`.
pub(super) fn simt_lanes(words: &[u32], threads: usize, out: u64) -> Vec<u32> {
    let mut mem = HashMap::new();
    simt::run_workgroup(words, threads, &mut mem);
    (0..threads as u64).map(|lane| mem[&(out + 4 * lane)]).collect()
}

fn named_id(words: &[u32], opcode: u32, name: &str) -> Option<u32> {
    spirv_ops(words).find_map(|(op, args)| {
        if op != opcode || args.len() < 2 {
            return None;
        }
        let bytes = args[1..].iter().flat_map(|w| w.to_le_bytes()).take_while(|&b| b != 0);
        bytes.eq(name.bytes()).then_some(args[0])
    })
}

/// Each `RADV.raw_desc` call's instruction and its constant flags.
fn raw_desc_flags(words: &[u32]) -> Vec<(u32, u32)> {
    let ext = named_id(words, OP_EXT_INST_IMPORT, RADV_RAW_DESC_EXT_NAME).expect("RADV.raw_desc import");
    let constants: HashMap<u32, u32> = spirv_ops(words).filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3).map(|(_, a)| (a[1], a[2])).collect();
    spirv_ops(words).filter(|(op, a)| *op == OP_EXT_INST && a[2] == ext).map(|(_, a)| (a[3], constants[&a[4]])).collect()
}

fn find_ext_inst_word_counts(words: &[u32], ext_name: &str) -> Vec<(u32, usize)> {
    let Some(id) = named_id(words, OP_EXT_INST_IMPORT, ext_name) else { return Vec::new() };
    spirv_ops(words)
        .filter(|(op, args)| *op == OP_EXT_INST && args.len() >= 4 && args[2] == id)
        .map(|(_, args)| (args[3], args.len() + 1))
        .collect()
}

#[test]
fn operandless_vop1_translates_whatever_its_unread_src0_holds() {
    let code = words_to_bytes(&[0x7e00_00ff, 0x7e00_36fa, 0x7e00_82f9, S_ENDPGM]);
    let opts = ShaderOptions::default();
    checked(&code, &opts);
}

#[test]
fn translates_all_shader_stages_and_validates() {
    let code = words_to_bytes(&[S_ENDPGM]);
    for stage in [
        ShaderStage::Compute,
        ShaderStage::Vertex,
        ShaderStage::Pixel,
        ShaderStage::Mesh,
        ShaderStage::Amplification,
        ShaderStage::Geometry,
        ShaderStage::Hull,
        ShaderStage::Domain,
    ] {
        let opts = ShaderOptions {
            stage,
            ..ShaderOptions::default()
        };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        assert_eq!(compiled.words[0], SPIRV_MAGIC);
        assert_eq!(compiled.words[1], SPIRV_VERSION_1_6);
        assert_spirv_valid(&compiled.as_bytes());
    }
}

#[test]
fn child_tree_fade_matches_root_and_slot_before_replacing_the_near_ramp() {
    use Arg::{Lit, S, V};
    const OUT: u64 = 0x1_0000_1000;
    const TABLE: u64 = 0x2_0000_0000;
    let mut body = Vec::new();
    for (reg, src) in [
        (7, Lit(0)), (11, Lit(0)), (15, Lit(0)), (0, Lit(1)), (8, S(1)),
        (9, Lit(OUT as u32)), (10, Lit((OUT >> 32) as u32)),
    ] {
        body.extend(assemble("v_mov_b32", Some(V(reg)), &[src], Mods::default()).unwrap());
    }
    body.resize(0x21c / 4, 0xbf80_0000);
    // The title reuses the register holding root Y for squared distance.
    body.extend(assemble("v_mov_b32", Some(V(11)), &[S(2)], Mods::default()).unwrap());
    body.extend(assemble("v_mov_b32", Some(V(6)), &[S(3)], Mods::default()).unwrap());
    body.resize(0x3658 / 4, 0xbf80_0000);
    body.extend(assemble("v_mov_b32", Some(V(6)), &[S(3)], Mods::default()).unwrap());
    body.resize(0x37ec / 4, 0xbf80_0000);
    body.extend(assemble("v_mul_f32", Some(V(8)), &[Lit(1f32.to_bits()), V(8)], Mods::default()).unwrap());
    body.extend([0xdc70_8000, 0x007d_0809]); // global_store_dword v[9:10], v8, off
    let opts = ShaderOptions {
        stage: ShaderStage::Compute, workgroup_size: [64, 1, 1], wave64: true,
        child_fade: true, ..ShaderOptions::default()
    };
    let compiled = translate_gfx10_to_spirv(&program(&[body]), &opts).unwrap();
    assert_spirv_valid(&compiled.as_bytes());
    let probe = |distance: f32, slot: u32, end: f32, scale: f32| {
        let mut push = [0; 64];
        push[super::TREE_FADE_WORD as usize] = scale.to_bits();
        push[1] = 0.25f32.to_bits();
        push[2] = (distance * distance).to_bits();
        push[3] = u32::from(end == 500.);
        push[super::TREE_FADE_WORD as usize + 3] = (TABLE >> 32) as u32;
        let mut mem = HashMap::new();
        let first = super::CHILD_HASH[3] >> (super::CHILD_SLOTS.leading_zeros() + 1);
        // Leave the tail unmapped. A load after the first hit or empty
        // entry faults in the interpreter. Slot zero is occupied for end > 0.
        let last = if end == 0. { 0 } else if slot == 1 { 2 } else { super::CHILD_PROBES - 1 };
        for i in 0..=last {
            let probe = first.wrapping_add(i.wrapping_mul(super::CHILD_HASH[3] | 1));
            let at = TABLE + 20 * u64::from(probe & (super::CHILD_SLOTS - 1));
            for (j, value) in [0, 0, 0, if i == 2 { slot << 8 } else { 0 }, end.to_bits()].into_iter().enumerate() {
                mem.insert(at + 4 * j as u64, value);
            }
        }
        let undefined = simt::rounded_lane_zero(&compiled.words, &push, &mut mem).undefined;
        assert!(undefined.is_empty());
        f32::from_bits(mem[&OUT])
    };
    assert_eq!(probe(290., 1, 300., 1.), 0.25);
    let run = |d, slot, end| probe(d, slot, end, 10.);
    assert_eq!(run(290., 2, 300.), 0.25);
    assert_eq!(run(290., 1, 0.), 0.25);
    for end in [300., 500.] {
        assert_eq!(run(end - 20., 1, end), 0.);
        assert!((run(end - 10., 1, end) - 0.5).abs() < 0.001);
        assert_eq!(run(end, 1, end), 1.);
    }
}

#[test]
fn packed_tree_fade_uses_the_selected_mesh_end_and_preserves_a_stronger_fade() {
    use Arg::{Lit, S, V};
    // Keep the culler's register inputs live through the three fade sites.
    // Store the float immediately before conversion to the dither byte.
    const OUT: u64 = 0x1_0000_1000;
    let mut body = Vec::new();
    for (dst, src) in [
        (V(2), Lit(0)), (V(4), Lit(0)), (V(16), S(1)), (V(21), S(2)), (V(5), Lit(0)), (S(52), S(4)), (S(55), S(5)),
        (V(6), Lit(OUT as u32)), (V(7), Lit((OUT >> 32) as u32)),
    ] {
        let op = if matches!(dst, V(_)) { "v_mov_b32" } else { "s_mov_b32" };
        body.extend(assemble(op, Some(dst), &[src], Mods::default()).unwrap());
    }
    for (offset, reg) in [(0x30c, 2), (0x65c, 16), (0x346c, 21), (0x35a0, 5)] {
        if offset == 0x35a0 {
            body.extend(assemble("v_mov_b32", Some(V(5)), &[S(3)], Mods::default()).unwrap());
        }
        body.resize(offset / 4, 0xbf80_0000); // s_nop
        body.extend(assemble("v_mul_f32", Some(V(reg)), &[Lit(1f32.to_bits()), V(reg)], Mods::default()).unwrap());
    }
    body.extend([0xdc70_8000, 0x007d_0506]); // global_store_dword v[6:7], v5, off
    let opts = ShaderOptions {
        stage: ShaderStage::Compute, workgroup_size: [64, 1, 1], wave64: true,
        tree_fade: true, ..ShaderOptions::default()
    };
    let compiled = translate_gfx10_to_spirv(&program(&[body]), &opts).unwrap();
    assert_spirv_valid(&compiled.as_bytes());
    let probe = |start: f32, distance: f32, stock: f32, scale: f32, table: u64, key: u32| {
        let mut push = [0; 64];
        push[1..6].copy_from_slice(&[start, distance, stock, 0.8, 25.0].map(f32::to_bits));
        let at = super::TREE_FADE_WORD as usize;
        push[at..at + 4].copy_from_slice(&[scale.to_bits(), 500.0f32.to_bits(), table as u32, (table >> 32) as u32]);
        let mut mem = HashMap::new();
        if table != 0 {
            let mut slot = KEY >> (super::PACKED_SLOTS.leading_zeros() + 1);
            // Exercise an immediate hit, an empty chain, and the last
            // allowed probe. No addresses past the terminating entry exist.
            let last = if key == 0 || scale == 2. { 0 } else { super::PACKED_PROBES - 1 };
            for probe in 0..=last {
                let addr = table + u64::from(slot) * 8;
                mem.insert(addr, if probe == last { key } else { KEY + 2 });
                mem.insert(addr + 4, (if scale == 2. {360f32} else {500f32}).to_bits());
                slot = slot.wrapping_add(KEY | 1) & (super::PACKED_SLOTS - 1);
            }
        }
        let undefined = simt::rounded_lane_zero(&compiled.words, &push, &mut mem).undefined;
        assert!(undefined.is_empty());
        f32::from_bits(mem[&OUT])
    };
    const KEY: u32 = 817790976;
    const TABLE: u64 = 0x2_0000_0000;
    let run = |start, distance, stock, scale| probe(start, distance, stock, scale, TABLE, KEY);
    // No selection or a colliding slot retains the independent stock fade.
    assert_eq!(probe(160., 440., 9., 10., 0, 0), 9.);
    assert_eq!(probe(160., 440., 9., 10., TABLE, KEY + 1), 9.);
    assert_eq!(probe(160., 440., 9., 10., TABLE, 0), 9.);
    for (scale, end) in [(2., 360.), (10., 500.)] {
        assert_eq!(run(160., end - 20., 0., scale), 255.);
        assert!((run(160., end - 10., 0., scale) - 127.5).abs() < 0.01);
        assert_eq!(run(160., end - 10., 200., scale), 200.);
        assert_eq!(run(160., end, 0., scale), 0.);
    }
    assert_eq!(run(160.0, 160.0, 7.0, 1.0), 7.0);
    assert_eq!(run(510.0, 511.0, 0.0, 10.0), 0.0);
}

#[test]
fn padded_compute_groups_write_exactly_one_word_per_active_lane() {
    let out = 0x2000_0000;
    let code = program(&[store_by_lane(4, 0, out)]);
    for threads in [20, 32] {
        let options = ShaderOptions { wave64: false, workgroup_size: [threads, 1, 1], ..ShaderOptions::default() };
        let compiled = checked(&code, &options);
        assert_eq!(compiled.workgroup_size, [32, 1, 1]);
        let lanes = stored_lanes(&compiled.words, 32, threads as usize, out);
        assert_eq!(lanes, (0..threads).collect::<Vec<_>>());
    }
}

fn stored_lanes(words: &[u32], group: usize, active: usize, out: u64) -> Vec<u32> {
    let mut mem = HashMap::new();
    let stores = simt::run_workgroup(words, group, &mut mem);
    assert_eq!(stores.len(), active, "destinations: {stores:#x?}");
    (0..active).map(|lane| {
        let at = out + 4 * lane as u64;
        assert_eq!(stores.get(&at), Some(&1), "stores to lane {lane}");
        mem[&at]
    }).collect()
}

/// On a GFX10.3 host, native buffer accesses carry RESOURCE_LEVEL (bit 24) in V# word 3, typed ones
/// with OOB_SELECT = 3 as on GFX11/GFX12, keep
/// every console 7-bit format 1..=77 natively (including GFX10-only formats that GFX12 drops),
/// map 0 and 78-127 to the empty 32_UINT entry, and fall back to software with `full_buffers`.
#[test]
fn gfx10_3_native_buffers_keep_console_formats_and_set_resource_level() {
    let words = [
        0xE030_1000, 0x8001_0100, // buffer_load_dword v1, v0, s[4:7], 0 offen
        0xE00C_2000, 0x8001_0400, // buffer_load_format_xyzw v[4:7], v0, s[4:7], 0 idxen
        0xE800_0000 | 75 << 19 | 3 << 16 | 1 << 13, 0x8001_0800, // tbuffer_load_format_xyzw v[8:11], v0, s[4:7], format 75, 0 idxen
        0xE070_1000, 0x8001_0100, // buffer_store_dword v1, v0, s[4:7], 0 offen
        0xF420_0302, 0xFA00_0000, // s_buffer_load_dword s12, s[4:7], 0
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let opts = ShaderOptions {
        target: Target { gfx: HostGfx::Gfx10_3, ..Target::default() },
        ..single_wave32()
    };
    let shader = translate_gfx10_to_spirv(&code, &opts).unwrap();
    assert!(shader.uses_raw_desc, "GFX10.3 uses native buffer instructions");
    let calls = find_ext_inst_word_counts(&shader.words, RADV_RAW_DESC_EXT_NAME);
    assert_eq!(
        calls.iter().map(|&(op, _)| op).collect::<Vec<_>>(),
        vec![
            RADV_RAW_DESC_BUFFER_LOAD,
            RADV_RAW_DESC_BUFFER_LOAD,
            RADV_RAW_DESC_BUFFER_LOAD,
            RADV_RAW_DESC_BUFFER_STORE,
            RADV_RAW_DESC_BUFFER_LOAD,
        ]
    );
    let insts = spirv_insts(&shader.words);
    let constants: HashMap<u32, u32> = insts
        .iter()
        .filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3)
        .map(|(_, a)| (a[1], a[2]))
        .collect();
    // Raw V# and typed V# both set RESOURCE_LEVEL (bit 24) on GFX10.3; typed ones are raw-bounds.
    let raw_w3 = 4 | 5 << 3 | 6 << 6 | 7 << 9 | 22 << 12 | 1 << 24;
    assert!(constants.values().any(|&v| v == raw_w3), "raw/scalar V# sets RESOURCE_LEVEL");
    assert!(constants.values().any(|&v| v == 0x3100_0000), "typed V# sets OOB_SELECT = 3 and RESOURCE_LEVEL");
    checked(&code, &ShaderOptions { strip_custom_ext_for_validation: true, ..opts.clone() });
    // full_buffers disables the native path on GFX10.3 as on GFX12.
    let full = translate_gfx10_to_spirv(&code, &ShaderOptions { full_buffers: true, ..opts }).unwrap();
    assert!(!full.uses_raw_desc);
    assert_spirv_valid(&full.as_bytes());
}

const TYPED_LOAD_TAP: u64 = 0x7DAD_0000;
const TYPED_STORE_TAP: u64 = 0x7DAE_0000;

#[test]
fn a_dynamic_vsharp_format_is_lowered_as_the_tables_say_for_all_128_formats() {
    assert_eq!(super::mem::gfx11_buffer_format(0), 0);
    assert_eq!(super::mem::gfx11_buffer_format(77), 63);
    assert!((78..128).all(|f| super::mem::gfx11_buffer_format(f) == 0));
    // buffer_load_format_xyzw v[4:7], off, s[4:7], 0
    let code = words_to_bytes(&[0xE00C_0000, 0x8001_0400, S_ENDPGM]);
    for gfx in [HostGfx::Gfx10_3, HostGfx::Gfx12] {
        let opts = ShaderOptions { target: Target { gfx, ..Target::default() }, ..ShaderOptions::default() };
        let words = translate_gfx10_to_spirv(&code, &opts).unwrap().words;
        let format_mask = if gfx == HostGfx::Gfx10_3 { 0x7F } else { 0x3F };
        let loaded = |fmt: u32, num_records: u32| {
            let mut sgprs = [0; 16];
            sgprs[4..8].copy_from_slice(&[0x1000, 0, num_records, 3 << 28 | fmt << 12 | 4 | 5 << 3 | 6 << 6 | 7 << 9]);
            let mut mem = HashMap::new();
            eval_spirv_lane0_traced_with_push(&words, &sgprs, &mut mem);
            let w3 = mem[&(TYPED_LOAD_TAP + 12)];
            (w3 >> 12 & format_mask, w3 & 0xFFF, mem[&(TYPED_LOAD_TAP + 16)] != 0x8000_0000)
        };
        for fmt in 0..128 {
            let entry = super::mem::gfx10_format_entry(fmt);
            let host = match gfx {
                HostGfx::Gfx10_3 if entry != 0 => fmt,
                HostGfx::Gfx10_3 => 0,
                _ => super::mem::gfx11_buffer_format(fmt),
            };
            if host == 0 {
                assert_eq!(loaded(fmt, u32::MAX), (20, 0, false), "{gfx:?} format {fmt}: no host format");
                continue;
            }
            let channels = entry >> 28 & 7;
            let bytes = (0..4).map(|c| entry >> (6 * c) & 0x3F).sum::<u32>() / 8;
            let selects = (0..4).fold(0, |s, c| s | if c < channels { 4 + c } else { u32::from(c == 3) } << (3 * c));
            assert_eq!(loaded(fmt, bytes), (host, selects, true), "{gfx:?} format {fmt}: an element of {bytes} bytes fits");
            assert_eq!(loaded(fmt, bytes - 1), (host, selects, false), "{gfx:?} format {fmt}: one byte short");
        }
    }
}

/// On GFX12 a typed access by index takes the card's strided `V#` (`idxen`) only where the console's descriptor cannot hang the card:
/// an element past its stride (`stride > 0 && offset + element > stride`), an address off the format's alignment, a FORMAT the host lacks,
/// OOB_SELECT 2 or 3, ADD_TID or swizzling all go to the unstrided raw `V#`.
#[test]
fn a_gfx12_typed_access_by_index_takes_the_strided_vsharp_only_where_it_cannot_hang() {
    const SELECTORS: u32 = 4 | 5 << 3 | 6 << 6 | 7 << 9;
    const RAW_RECORDS: u32 = 0x7FFF_FFF0;
    const RECORDS: u32 = 8;
    const INDEX: u32 = 5;
    // 10_11_11_UNORM is a console format GFX12 does not have.
    assert_eq!(super::mem::gfx11_buffer_format(30), 0);
    let opts = ShaderOptions { target: Target { gfx: HostGfx::Gfx12, ..Target::default() }, ..ShaderOptions::default() };
    // v_mov_b32 v0, 5, then buffer_load_format_x / buffer_store_format_x v4, v0, s[4:7], 0 idxen offset:`offset`.
    let program = |op: u32, offset: u32| words_to_bytes(&[0x7E00_0285, 0xE000_2000 | op << 18 | offset, 0x8001_0400, S_ENDPGM]);
    // (case, [w0, extra w1 bits], stride, FORMAT, [OOB_SELECT, extra w3 bits], offset, strided)
    type Case = (&'static str, [u32; 2], u32, u32, [u32; 2], u32, bool);
    let cases: [Case; 19] = [
        ("32_FLOAT in a stride of 4", [0x1000, 0], 4, 22, [0, 0], 0, true),
        ("32_FLOAT in a stride of 16, OOB_SELECT 1", [0x1000, 0], 16, 22, [1, 0], 0, true),
        ("CACHE_SWIZZLE is no swizzle", [0x1000, 1 << 30], 4, 22, [0, 0], 0, true),
        ("16_16_16_16 at offset 8 of a stride of 16", [0x1000, 0], 16, 71, [0, 0], 8, true),
        ("8_UNORM at any byte", [0x1003, 0], 3, 1, [0, 0], 1, true),
        ("an element past the stride", [0x1000, 0], 2, 22, [0, 0], 0, false),
        ("16_UNORM in a stride of 1 (measured hang)", [0x1000, 0], 1, 7, [0, 0], 0, false),
        ("offset + element past the stride", [0x1000, 0], 8, 22, [0, 0], 8, false),
        ("stride 0", [0x1000, 0], 0, 22, [1, 0], 0, false),
        ("base off the format's alignment", [0x1002, 0], 4, 22, [0, 0], 0, false),
        ("stride off the format's alignment", [0x1000, 0], 6, 22, [0, 0], 0, false),
        ("offset off the format's alignment", [0x1000, 0], 16, 22, [0, 0], 2, false),
        ("16_16_16_16 two bytes off", [0x1002, 0], 16, 71, [0, 0], 0, false),
        ("OOB_SELECT 2", [0x1000, 0], 4, 22, [2, 0], 0, false),
        ("OOB_SELECT 3", [0x1000, 0], 4, 22, [3, 0], 0, false),
        ("ADD_TID_ENABLE", [0x1000, 0], 4, 22, [0, 1 << 23], 0, false),
        ("SWIZZLE_ENABLE", [0x1000, 1 << 31], 4, 22, [0, 0], 0, false),
        ("FORMAT 0", [0x1000, 0], 4, 0, [0, 0], 0, false),
        ("10_11_11_UNORM, which GFX12 lacks", [0x1000, 0], 4, 30, [0, 0], 0, false),
    ];
    for (access, op, tap) in [("load", 0, TYPED_LOAD_TAP), ("store", 4, TYPED_STORE_TAP)] {
        for (case, [w0, w1_bits], stride, format, [oob, w3_bits], offset, strided) in cases {
            let words = translate_gfx10_to_spirv(&program(op, offset), &opts).unwrap().words;
            let w1 = w1_bits | stride << 16;
            let w3 = oob << 28 | w3_bits | format << 12 | SELECTORS;
            let mut sgprs = [0; 16];
            sgprs[4..8].copy_from_slice(&[w0, w1, RECORDS, w3]);
            let mut mem = HashMap::new();
            eval_spirv_lane0_traced_with_push(&words, &sgprs, &mut mem);
            let [host_w0, host_w1, records, host_w3, voff, soff, index, at]: [u32; 8] = std::array::from_fn(|k| mem[&(tap + 4 * k as u64)]);
            if strided {
                assert_eq!([host_w0, host_w1, records], [w0, stride << 16, RECORDS], "{access}, {case}: the console's base, stride and records");
                assert_eq!(host_w3 >> 28 & 3, 1, "{access}, {case}: OOB_SELECT 1 checks the index alone");
                assert_eq!(host_w3 >> 12 & 0x3F, super::mem::gfx11_buffer_format(format), "{access}, {case}: the host's FORMAT");
                assert_eq!(host_w3 & 1 << 23, 0, "{access}, {case}: no ADD_TID_ENABLE");
                assert_eq!([voff, soff, index, at], [0, 0, INDEX, offset], "{access}, {case}: by index at the instruction's offset");
            } else {
                assert_eq!([records, host_w3 >> 28 & 3, index], [RAW_RECORDS, 3, 0], "{access}, {case}: the unstrided raw V#, no index");
                assert_eq!(host_w1 >> 16 & 0x3FFF, 0, "{access}, {case}: no stride on the raw V#");
            }
        }
    }
}

#[test]
fn compute_implicit_lod_uses_the_enabled_derivative_group() {
    let code = words_to_bytes(&[0xF080_0F08, 0x0042_0004, S_ENDPGM]);
    for (size, groups, expected) in [
        ([32, 1, 1], [true, true], Some(EXEC_MODE_DERIVATIVE_GROUP_LINEAR_KHR)),
        ([8, 8, 1], [true, true], Some(EXEC_MODE_DERIVATIVE_GROUP_LINEAR_KHR)),
        ([8, 8, 1], [false, true], None),
        ([8, 8, 1], [true, false], Some(EXEC_MODE_DERIVATIVE_GROUP_LINEAR_KHR)),
        ([8, 8, 1], [false, false], None),
    ] {
        let shader = translate_gfx10_to_spirv(&code, &ShaderOptions {
            workgroup_size: size,
            target: Target { compute_derivative_groups: groups, ..Target::default() },
            strip_custom_ext_for_validation: true,
            ..ShaderOptions::default()
        }).unwrap();
        let derivative = |m| matches!(m, EXEC_MODE_DERIVATIVE_GROUP_LINEAR_KHR | EXEC_MODE_DERIVATIVE_GROUP_QUADS_KHR);
        let modes: Vec<u32> = spirv_ops(&shader.words).filter(|&(op, a)| op == OP_EXECUTION_MODE && derivative(a[1])).map(|(_, a)| a[1]).collect();
        assert_eq!(modes, expected.into_iter().collect::<Vec<_>>(), "{size:?} {groups:?}");
        assert_spirv_valid(&shader.as_bytes());
    }
}

#[test]
fn radv_raw_desc_sample_and_uav_contract() {
    let words = [
        0xF080_0F08, 0x0042_0004, // image_sample v[0:3], v[4:5], s[8:15], s[16:19] dmask:0xf dim:2D
        0xF000_0F08, 0x0002_0804, // image_load v[8:11], v[4:5], s[8:15] dmask:0xf dim:2D
        0xF020_0F08, 0x0002_0004, // image_store v[0:3], v[4:5], s[8:15] dmask:0xf dim:2D
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let prod_opts = ShaderOptions::default();
    let prod = translate_gfx10_to_spirv(&code, &prod_opts).unwrap();
    assert!(prod.uses_raw_desc);
    let calls = find_ext_inst_word_counts(&prod.words, RADV_RAW_DESC_EXT_NAME);
    assert_eq!(
        calls,
        vec![
            (RADV_RAW_DESC_SAMPLE, 13),
            (RADV_RAW_DESC_UAV_LOAD, 9),
            (RADV_RAW_DESC_UAV_STORE, 10),
        ]
    );

    let val_opts = ShaderOptions {
        strip_custom_ext_for_validation: true,
        ..prod_opts
    };
    checked(&code, &val_opts);
}

#[test]
fn radv_bvh64_intersect_ray_contract() {
    // MIMG opcode 0xe7 ((w0 >> 18) & 0x7f = 0x67, w0 & 1 = 1), r128=1 (w0 bit 15)
    let words = [
        0xF19C_8F01, 0x0002_0004, // image_bvh64_intersect_ray v[0:3], v[4:15], s[8:11]
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let prod_opts = ShaderOptions::default();
    let prod = translate_gfx10_to_spirv(&code, &prod_opts).unwrap();
    assert!(prod.uses_bvh64);
    let calls = find_ext_inst_word_counts(&prod.words, RADV_BVH64_EXT_NAME);
    assert_eq!(calls, vec![(RADV_BVH64_INTERSECT_RAY, 11)]);

    let val_opts = ShaderOptions {
        strip_custom_ext_for_validation: true,
        ..prod_opts
    };
    checked(&code, &val_opts);
}

/// An a16 ray's direction and inverse direction are the six halves after its origin in order, two
/// to a dword: what reaches the intersection is `dir.x dir.y`, `dir.z inv.x`, `inv.y inv.z`.
#[test]
fn an_a16_ray_takes_its_halves_in_order() {
    // 1, 2, -0.5 and 4, 0.25, -8 as halves, after the node, tmax and origin.
    let dwords = [0x40, 0, 0x4000_0000, 0, 0, 0, 0x3C00 | 0x4000 << 16, 0xB800 | 0x4400 << 16, 0x3400 | 0xC800 << 16];
    let halves = [0x3C00, 0x4000, 0xB800, 0x4400, 0x3400, 0xC800];
    let mut insns: Vec<Vec<u32>> = dwords
        .iter()
        .enumerate()
        .map(|(k, &v)| v_mov(4 + k as u8, v))
        .collect();
    insns.push(vec![0xF19C_8F01, 0x4002_0004]);
    let code = program(&insns);
    for ray_nodes in [super::RayNodes::Native, super::RayNodes::Lowered] {
        let options = ShaderOptions { target: Target { ray_nodes, ..Target::default() }, ..ShaderOptions::default() };
        let words = translate_gfx10_to_spirv(&code, &options).unwrap().words;
        let insts = spirv_insts(&words);
        let def = |id: u32| {
            insts
                .iter()
                .find(|(op, a)| !matches!(*op, OP_NAME | OP_MEMBER_NAME | OP_DECORATE | OP_MEMBER_DECORATE) && a.len() > 1 && a[1] == id)
                .copied()
        };
        let constant = |mut id: u32| loop {
            match def(id) {
                Some((OP_CONSTANT, a)) => return a[2],
                Some((OP_BITCAST | OP_COPY_OBJECT, a)) => id = a[2],
                other => panic!("{ray_nodes:?}: {id} is {other:?}, not a constant dword"),
            }
        };
        let mut got = Vec::new();
        for (op, a) in &insts {
            if *op != OP_COMPOSITE_CONSTRUCT || a.len() != 5 {
                continue;
            }
            let picks: Option<Vec<u32>> = a[2..]
                .iter()
                .map(|&c| match def(c) {
                    Some((OP_COMPOSITE_EXTRACT, e)) => match def(e[2]) {
                        Some((OP_EXT_INST, u)) if u[3] == GLSL_UNPACK_HALF_2X16 => {
                            Some(constant(u[4]) >> (16 * e[3]) & 0xFFFF)
                        }
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            if let Some(picks) = picks {
                got.extend(picks);
            }
        }
        assert_eq!(got, halves, "{ray_nodes:?}");
    }
}

#[test]
fn lowered_ray_nodes_intersect_in_spirv_and_validate() {
    for words in [[0xF19C_8F01, 0x0002_0004, S_ENDPGM], [0xF198_8F01, 0x0002_0004, S_ENDPGM]] {
        let code = words_to_bytes(&words);
        let options = ShaderOptions { target: Target { ray_nodes: super::RayNodes::Lowered, ..Target::default() }, ..ShaderOptions::default() };
        let lowered = translate_gfx10_to_spirv(&code, &options).unwrap();
        assert!(!lowered.uses_bvh64);
        assert!(find_ext_inst_word_counts(&lowered.words, RADV_BVH64_EXT_NAME).is_empty());
        assert_spirv_valid(&lowered.as_bytes());
    }
    let code = words_to_bytes(&[0xF19C_8F01, 0x0002_0004, 0xF19C_8F01, 0x0002_1004, S_ENDPGM]);
    let options = ShaderOptions { target: Target { ray_nodes: super::RayNodes::Lowered, ..Target::default() }, ..ShaderOptions::default() };
    let twice = translate_gfx10_to_spirv(&code, &options).unwrap();
    let count = |op: u32| spirv_insts(&twice.words).iter().filter(|i| i.0 == op).count();
    assert_eq!((count(OP_FUNCTION), count(OP_FUNCTION_CALL)), (2, 2));
    assert_spirv_valid(&twice.as_bytes());
    // NVIDIA's seams together: the node words rebased into the arena.
    let target = Target {
        ray_nodes: super::RayNodes::Lowered,
        descriptors: super::Descriptors::Indexed,
        addresses: super::Addresses::Rebased,
        ..Target::default()
    };
    checked(&code, &ShaderOptions { target, ..options.clone() });
}

#[test]
fn pixel_shader_interp_wqm_demote_and_compr_export_validates() {
    let words = [
        0xBEFE_0A7E, // s_wqm_b64 exec, exec
        0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
        0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
        0x7C22_0480, // v_cmpx_lt_f32 0, v2
        0xD52F_0004, 0x0002_0502, // v_cvt_pkrtz_f16_f32 v4, v2, v2
        0xF800_1C0F, 0x0000_0404, // exp mrt0 v4, v4, v4, v4 compr done vm
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let opts = ShaderOptions { stage: ShaderStage::Pixel, ps_input_addr: 0x2 | (0xF << 8), ..ShaderOptions::default() };
    let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
    assert!(compiled.uses_demote);
    assert_spirv_valid(&compiled.as_bytes());
}

#[test]
fn a_no_kill_pipeline_still_demotes_if_the_final_export_has_partial_exec() {
    for (control, restore, demotes) in [
        (0x10, false, true),
        (0x1410, false, true),
        (0x10, true, false),
        (0x1410, true, false),
        (0, true, true),
        (0x70, true, true),
    ] {
        let mut words = vec![
            0xBEFE_0A7E, // s_wqm_b64 exec, exec
            0xBE86_047E, // s_mov_b64 s[6:7], exec
            0xC808_0000, // v_interp_p1_f32 v2, v0, attr0.x
            0xC809_0001, // v_interp_p2_f32 v2, v1, attr0.x
            0x7C22_0480, // v_cmpx_lt_f32 0, v2
        ];
        if restore {
            words.push(0xBEFE_0406); // s_mov_b64 exec, s[6:7]
        }
        words.extend([0xF800_180F, 0x0202_0202, S_ENDPGM]); // exp mrt0 v2, v2, v2, v2 done vm
        let opts = ShaderOptions { stage: ShaderStage::Pixel, ps_input_addr: 0x2, db_shader_control: control, ..ShaderOptions::default() };
        let compiled = checked(&words_to_bytes(&words), &opts);
        let emitted = spirv_ops(&compiled.words).any(|(op, _)| op == OP_DEMOTE_TO_HELPER_INVOCATION);
        assert_eq!((emitted, compiled.uses_demote), (demotes, demotes), "control={control:#x} restore={restore}");
    }
}

#[test]
fn dual_source_blend_puts_the_second_export_at_location_0_index_1() {
    let code = words_to_bytes(&[
        0xf800_000f, 0x0302_0302, // exp mrt0 v2, v3, v2, v3
        0xf800_181f, 0x0504_0504, // exp mrt1 v4, v5, v4, v5 done vm
        S_ENDPGM,
    ]);
    let decorations = |dual: bool| {
        let opts = ShaderOptions {
            stage: ShaderStage::Pixel,
            ps_dual_source: dual,
            ps_col_format: 0x44,
            ps_shader_mask: if dual { 0xf0 } else { 0xff },
            ..ShaderOptions::default()
        };
        let out = checked(&code, &opts);
        let insts = spirv_insts(&out.words);
        let of = |dec: u32| -> BTreeSet<(u32, u32)> {
            insts.iter().filter(|&&(op, a)| op == OP_DECORATE && a[1] == dec).map(|&(_, a)| (a[0], a[2])).collect()
        };
        let locations = of(DEC_LOCATION);
        let indices: HashMap<_, _> = of(DEC_INDEX).into_iter().collect();
        if dual {
            let stores: Vec<_> = insts.iter().filter_map(|&(op, a)| {
                (op == OP_STORE).then(|| indices.get(&a[0]).copied()).flatten()
            }).collect();
            assert_eq!(stores, [0, 1]);
        }
        (locations, indices)
    };

    let (locations, indices) = decorations(true);
    assert_eq!(locations.len(), 2);
    assert!(locations.iter().all(|&(_, loc)| loc == 0));
    assert_eq!(indices.len(), 2);

    let (locations, indices) = decorations(false);
    let mut plain: Vec<u32> = locations.iter().map(|&(_, loc)| loc).collect();
    plain.sort_unstable();
    assert_eq!(plain, vec![0, 1], "without dual-source blending each export keeps its own location");
    assert!(indices.is_empty());
}

#[test]
fn sparse_shader_mask_routes_dense_exports_to_sv_target_0_2_4() {
    // `PS_DecorationBlend_*`: CB_SHADER_MASK enables targets 0, 2 and 4; the code exports mrt0..mrt2.
    let code = words_to_bytes(&[
        0xf800_000f, 0x0302_0100, // exp mrt0 v0, v1, v2, v3
        0xf800_001f, 0x0302_0100, // exp mrt1 v0, v1, v2, v3
        0xf800_082f, 0x0302_0100, // exp mrt2 v0, v1, v2, v3 done
        S_ENDPGM,
    ]);
    let locations = |col: u32, mask: u32| {
        let out = checked(&code, &ShaderOptions {
            stage: ShaderStage::Pixel,
            ps_col_format: col,
            ps_shader_mask: mask,
            ..ShaderOptions::default()
        });
        let mut locs: Vec<u32> = spirv_insts(&out.words)
            .iter()
            .filter(|&&(op, a)| op == OP_DECORATE && a[1] == DEC_LOCATION)
            .map(|&(_, a)| a[2])
            .collect();
        locs.sort_unstable();
        locs
    };
    // The FSSM routing formats (`native::dense_color_format`) put the exports at the enabled targets.
    let col = crate::native::dense_color_format(0x000f_0f0f, 0b111).unwrap();
    assert_eq!(locations(col, 0x000f_0f0f), [0, 2, 4]);
    // Without the mask each export keeps its own location, as before.
    assert_eq!(locations(0, 0), [0, 1, 2]);
}

#[test]
fn per_vertex_interpolation_uses_one_barycentric_builtin_per_family() {
    let code = words_to_bytes(&[
        0xc810_0000, 0xc811_0001, // attr0.x with the first interpolation set
        0xc814_0102, 0xc815_0103, // attr0.y with the second interpolation set
        0xf800_180f, 0x0504_0504, S_ENDPGM,
    ]);
    for (input, builtin, interpolation) in [
        (0x06, BUILTIN_BARY_COORD_KHR, GLSL_INTERPOLATE_AT_CENTROID),
        (0x60, BUILTIN_BARY_COORD_NO_PERSP_KHR, GLSL_INTERPOLATE_AT_CENTROID),
        (0x03, BUILTIN_BARY_COORD_KHR, GLSL_INTERPOLATE_AT_SAMPLE),
        (0x30, BUILTIN_BARY_COORD_NO_PERSP_KHR, GLSL_INTERPOLATE_AT_SAMPLE),
    ] {
        let output = checked(&code, &ShaderOptions {
            stage: ShaderStage::Pixel,
            wave64: false,
            ps_input_addr: input,
            ..ShaderOptions::default()
        });
        assert_eq!(
            spirv_insts(&output.words).iter()
                .filter(|&&(op, a)| op == OP_DECORATE && a[1] == DEC_BUILTIN && a[2] == builtin)
                .count(),
            1,
        );
        assert!(find_ext_inst_word_counts(&output.words, "GLSL.std.450")
            .iter().any(|&(op, _)| op == interpolation));
    }
}

#[test]
fn half_pixel_interp_uses_packed_vertices_only_when_p2_rounds_locally() {
    use crate::native::PS_INPUT_FP16;
    let code = |first: u32, second: u32| words_to_bytes(&[
        0xbfa4_0000 | first,
        0xd742_0002, 0x0202_0000, // v_interp_p1ll_f16 v2, v0, attr0.x
        0xd75a_0002, 0x040a_0200, // v_interp_p2_f16 v2, v1, attr0.x, v2
        0xbfa4_0000 | second,
        0xd742_0003, 0x0202_0040, // v_interp_p1ll_f16 v3, v0, attr0.y
        0xd75a_0003, 0x040e_0240, // v_interp_p2_f16 v3, v1, attr0.y, v3
        0xf800_180f, 0x0302_0302, // exp mrt0 v2, v3, v2, v3 done vm
        S_ENDPGM,
    ]);
    for (first, second, native_rtz, barycentric, per_vertex, execution_rtz) in [
        (0, 0, false, true, false, false),
        (12, 12, true, true, false, true),
        (12, 12, false, true, true, false),
        (0, 12, true, true, true, false),
        (0, 12, true, false, false, false),
    ] {
        let opts = ShaderOptions {
            stage: ShaderStage::Pixel,
            wave64: false,
            ps_input_addr: 1 << 5, // linear center
            ps_input_cntl: vec![PS_INPUT_FP16],
            target: Target {
                rounds_halves_toward_zero: native_rtz,
                fragment_barycentric: barycentric,
                ..Target::default()
            },
            ..ShaderOptions::default()
        };
        let code = code(first, second);
        let out = translate_gfx10_to_spirv(&code, &opts).unwrap();
        assert_eq!(super::rect_interpolates_all(&code, &opts), !per_vertex);
        assert_spirv_valid(&out.as_bytes());
        let insts = spirv_insts(&out.words);
        assert_eq!(insts.iter().any(|&(op, a)| op == OP_DECORATE && a[1] == DEC_PER_VERTEX_KHR), per_vertex);
        assert_eq!(insts.iter().any(|&(op, a)| op == OP_CAPABILITY && a[0] == CAP_STORAGE_INPUT_OUTPUT_16), !per_vertex);
        assert_eq!(insts.iter().any(|&(op, a)| op == OP_EXECUTION_MODE && a[1] == EXEC_MODE_ROUNDING_MODE_RTZ), execution_rtz);
    }
}

#[test]
fn a_flat_read_among_interpolated_halves_needs_a_rectangle_copy() {
    let code = words_to_bytes(&[
        0xd742_0002, 0x0202_0000, 0xd75a_0002, 0x040a_0200, // attr0.x, linear center
        0xc80e_0102, // v_interp_mov_f32 v3, p0, attr0.y
        0xf800_180f, 0x0302_0302, S_ENDPGM,
    ]);
    let opts = ShaderOptions {
        stage: ShaderStage::Pixel,
        ps_input_addr: 1 << 5,
        ps_input_cntl: vec![crate::native::PS_INPUT_FP16],
        ..ShaderOptions::default()
    };
    let out = translate_gfx10_to_spirv(&code, &opts).unwrap();
    assert_eq!(super::rect_gs::pixel_reads(&out.words).unwrap().copy, [0]);
    assert!(!super::rect_interpolates_all(&code, &opts));
}

#[test]
fn split_qualifiers_keep_only_the_local_rounding_attribute_per_vertex() {
    use crate::native::PS_INPUT_FP16;
    let code = words_to_bytes(&[
        // attr0.x: linear center, nearest.
        0xd742_0004, 0x0202_0000, 0xd75a_0004, 0x0412_0200,
        0xbfa4_000c,
        // attr0.y: linear centroid, locally toward zero.
        0xd742_0005, 0x0202_0440, 0xd75a_0005, 0x0416_0640,
        0xbfa4_0000,
        // attr1: same two interpolation sets, but both are nearest.
        0xd742_0006, 0x0202_0001, 0xd75a_0006, 0x041a_0201,
        0xd742_0007, 0x0202_0441, 0xd75a_0007, 0x041e_0641,
        0xf800_180f, 0x0706_0504, S_ENDPGM,
    ]);
    let mut opts = ShaderOptions {
        stage: ShaderStage::Pixel,
        wave64: false,
        ps_input_addr: (1 << 5) | (1 << 6),
        ps_input_cntl: vec![PS_INPUT_FP16, PS_INPUT_FP16 | 1],
        ..ShaderOptions::default()
    };
    opts.ps_input_splits = super::pixel_splits(&code, &opts.ps_input_cntl, opts.ps_in_control, &opts);
    assert_eq!(opts.ps_input_splits, vec![(1, 6)]);
    let out = checked(&code, &opts);
    let insts = spirv_insts(&out.words);
    let per_vertex: Vec<_> = insts.iter().filter(|&&(op, a)| op == OP_DECORATE && a[1] == DEC_PER_VERTEX_KHR).map(|&(_op, a)| a[0]).collect();
    assert_eq!(per_vertex.len(), 1);
    assert!(insts.iter().any(|&(op, a)| op == OP_DECORATE && a == [per_vertex[0], DEC_LOCATION, 0]));
    assert!(insts.iter().any(|&(op, a)| op == OP_DECORATE && a[1] == DEC_LOCATION && a[2] == 6));

    opts.target.fragment_barycentric = false;
    assert_eq!(super::pixel_splits(&code, &opts.ps_input_cntl, opts.ps_in_control, &opts), vec![(0, 6), (1, 6)]);

    // Two sets in the same family can also use a sample and center. There's still one
    // BaryCoordNoPerspKHR input and the sample location is evaluated explicitly.
    opts.target.fragment_barycentric = true;
    opts.ps_input_addr = (1 << 4) | (1 << 5);
    opts.ps_input_splits = super::pixel_splits(&code, &opts.ps_input_cntl, opts.ps_in_control, &opts);
    assert_eq!(opts.ps_input_splits, vec![(1, 5)]);
    let out = checked(&code, &opts);
    assert!(find_ext_inst_word_counts(&out.words, "GLSL.std.450").iter().any(|&(op, _)| op == GLSL_INTERPOLATE_AT_SAMPLE));
}

#[test]
fn mesh_shader_alloc_and_exports_validates() {
    let words = [
        0xBEFC_03FF, 0x0000_1003, // s_mov_b32 m0, 0x1003
        0xBF90_0009, // s_sendmsg 9 (GS_ALLOC_REQ)
        0xF800_08CF, 0x0302_0100, // exp pos0 v0, v1, v2, v3 done
        0xF800_0141, 0x0000_0004, // exp prim v4, off, off, off
        0xF800_020F, 0x0302_0100, // exp param0 v0, v1, v2, v3
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let opts = ShaderOptions {
        stage: ShaderStage::Mesh,
        mesh_max_vertices: 64,
        mesh_max_primitives: 64,
        mesh_topology: MeshTopology::Triangles,
        ..ShaderOptions::default()
    };
    checked(&code, &opts);
}

const SAMPLE_TAP: u64 = 0xDE5C_0000;

/// The T# and S# the module's `RADV.raw_desc` sample receives, run with `sgprs` as its user SGPRs.
fn sampled_descriptors(words: &[u32], sgprs: &[u32; 16]) -> ([u32; 8], [u32; 4]) {
    let mut mem = HashMap::new();
    eval_spirv_lane0_traced_with_push(words, sgprs, &mut mem);
    let tapped = |k: u64| mem[&(SAMPLE_TAP + 4 * k)];
    (std::array::from_fn(|k| tapped(k as u64)), std::array::from_fn(|k| tapped(8 + k as u64)))
}

#[test]
fn raw_desc_t_sharp_is_moved_back_to_the_host_s_bits_only_on_gfx12() {
    let words = [
        0xBE90_03FF, 0x0000_0123, // s_mov_b32 s16, 0x123
        0xBE91_03FF, 0x0123_4567, // s_mov_b32 s17, 0x01234567
        0xBE92_03FF, 0x2000_0001, // s_mov_b32 s18, 0x20000001
        0xBE93_03FF, 0xC000_0005, // s_mov_b32 s19, 0xc0000005
        0xF080_0F08, 0x0082_0004, // image_sample v[0:3], v[4:5], s[8:15], s[16:19]
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let t_sharp = [0x1111_1111, 0x3E00_2222, 0x3333_3333, 0x0005_A444, 0x5555_5555, 0x6666_6666, 0x7777_7777, 0x8888_8888];
    let mut sgprs = [0; 16];
    sgprs[8..].copy_from_slice(&t_sharp);
    let sampled = |host_gfx| {
        let opts = ShaderOptions { target: Target { gfx: host_gfx, ..Target::default() }, ..ShaderOptions::default() };
        sampled_descriptors(&translate_gfx10_to_spirv(&code, &opts).unwrap().words, &sgprs)
    };
    let (old_t, old_s) = sampled(HostGfx::Gfx10_3);
    let (new_t, new_s) = sampled(HostGfx::Gfx12);
    assert_eq!(old_t, t_sharp);
    assert_eq!(old_s, [0x123, 0x0123_4567, 0x2000_0001, 0xC000_0005], "the S# is what the program stored in s[16:19]");
    assert_eq!(sampled(HostGfx::Gfx11).0, old_t, "GFX11 keeps the console's mip range bits: its T# goes as it is");
    assert_ne!(new_t, old_t, "GFX12's T# comes back from the console's mip range bits (#419)");
    // Control, the S# is converted for GFX12: the comparison sees a conversion.
    assert_ne!(new_s, old_s, "a literal S# is converted per generation");
}

#[test]
fn no_lds_multiwave_buffer_exchange_gets_buffer_barrier_semantics() {
    let store = [0xE070_2000, 0x8001_0201]; // buffer_store_dword v2, v1, s[4:7], 0 idxen
    let load = [0xE030_2000, 0x8001_0000]; // buffer_load_dword v0, v0, s[4:7], 0 idxen
    let lds = [0xD834_0000, 0x0000_0203]; // ds_write_b32 v3, v2
    let barrier = [0xBF8A_0000];
    let base = MEM_SEM_ACQUIRE_RELEASE | MEM_SEM_WORKGROUP_MEMORY;
    let options = ShaderOptions { workgroup_size: [128, 1, 1], lds_bytes: 128, full_buffers: true, ..ShaderOptions::default() };
    for (parts, wave64, size, expected) in [
        (vec![&store[..], &barrier, &load], true, 128, base | MEM_SEM_UNIFORM_MEMORY),
        (vec![&store[..], &barrier, &load], false, 64, base | MEM_SEM_UNIFORM_MEMORY),
        (vec![&store[..], &barrier, &load], true, 64, base),
        (vec![&store[..], &lds, &barrier, &load], true, 128, base),
        (vec![&store[..], &barrier], true, 128, base),
        (vec![&barrier[..], &load], true, 128, base),
    ] {
        let code = parts.into_iter().flatten().copied().chain([S_ENDPGM]).collect::<Vec<_>>();
        let opts = ShaderOptions { wave64, workgroup_size: [size, 1, 1], ..options.clone() };
        let shader = translate_gfx10_to_spirv(&words_to_bytes(&code), &opts).unwrap();
        let insts = spirv_insts(&shader.words);
        let barriers: Vec<_> = insts.iter().filter(|(opcode, _)| *opcode == OP_CONTROL_BARRIER).collect();
        assert_eq!(barriers.len(), 1);
        let operand = barriers[0].1[2];
        let semantics = insts.iter().find(|(opcode, args)| *opcode == OP_CONSTANT && args[1] == operand).unwrap().1[2];
        assert_eq!(semantics, expected);
        let volatile_load = insts.iter().any(|(opcode, args)| *opcode == OP_LOAD && args.get(3).is_some_and(|mask| mask & MEM_ACCESS_VOLATILE != 0));
        assert_eq!(volatile_load, expected != base);
        assert_spirv_valid(&shader.as_bytes());
    }
}

#[test]
fn image_barrier_does_not_enable_unrelated_buffer_memory_access() {
    let image_store = [0xF020_1F08, 0x0003_000A];
    let image_load = [0xF000_1108, 0x0003_0200];
    let buffer_store = [0xE070_2000, 0x8001_0201];
    let buffer_load = [0xE030_2000, 0x8001_0000];
    let barrier = [0xBF8A_0000];
    let base = MEM_SEM_ACQUIRE_RELEASE | MEM_SEM_WORKGROUP_MEMORY;
    let opts = ShaderOptions { workgroup_size: [128, 1, 1], strip_custom_ext_for_validation: true, ..ShaderOptions::default() };
    for (parts, extras) in [
        (vec![&image_store[..], &barrier, &image_load, &buffer_load], MEM_SEM_IMAGE_MEMORY),
        (vec![&image_store[..], &barrier, &buffer_load], 0),
        (vec![&image_store[..], &buffer_store, &barrier, &image_load, &buffer_load], MEM_SEM_IMAGE_MEMORY | MEM_SEM_UNIFORM_MEMORY),
    ] {
        let code = parts.into_iter().flatten().copied().chain([S_ENDPGM]).collect::<Vec<_>>();
        let shader = translate_gfx10_to_spirv(&words_to_bytes(&code), &opts).unwrap();
        let insts = spirv_insts(&shader.words);
        let operand = insts.iter().find(|(opcode, _)| *opcode == OP_CONTROL_BARRIER).unwrap().1[2];
        let semantics = insts.iter().find(|(opcode, args)| *opcode == OP_CONSTANT && args[1] == operand).unwrap().1[2];
        assert_eq!(semantics, base | extras);
        let volatile_load = insts.iter().any(|(opcode, args)| *opcode == OP_LOAD && args.get(3).is_some_and(|mask| mask & MEM_ACCESS_VOLATILE != 0));
        assert_eq!(volatile_load, extras & MEM_SEM_UNIFORM_MEMORY != 0);
        assert_spirv_valid(&shader.as_bytes());
    }
}

#[test]
fn native_buffer_scalar_and_image_coherence_flags() {
    let buf_store = |glc: bool| [0xE070_2000 | (u32::from(glc) << 14), 0x8001_0201]; // buffer_store_dword
    let buf_load = |glc: bool| [0xE030_2000 | (u32::from(glc) << 14), 0x8001_0000]; // buffer_load_dword
    let fmt_store = |glc: bool| [0xE010_2000 | (u32::from(glc) << 14), 0x8001_0201]; // buffer_store_format_x
    let fmt_load = |glc: bool| [0xE000_2000 | (u32::from(glc) << 14), 0x8001_0000]; // buffer_load_format_x
    let sbuf_load = |glc: bool| [0xF420_0200 | (u32::from(glc) << 16), 0x0800_0000]; // s_buffer_load_dword
    let img_store = |glc: bool| [0xF020_1108 | (u32::from(glc) << 13), 0x0003_000A]; // image_store 2d
    let img_load = |glc: bool| [0xF000_1108 | (u32::from(glc) << 13), 0x0003_0200]; // image_load 2d
    let img_store_mip = |glc: bool| [0xF024_1108 | (u32::from(glc) << 13), 0x0003_000A]; // image_store_mip 2d
    let img_load_mip = |glc: bool| [0xF004_1108 | (u32::from(glc) << 13), 0x0003_0200]; // image_load_mip 2d
    let img_atomic_add_rtn = [0xF048_1108 | (1 << 13), 0x0003_0200]; // image_atomic_add 2d glc (return-prev)
    let lds = [0xD834_0000, 0x0000_0203]; // ds_write_b32
    let barrier = [0xBF8A_0000];

    let gfx12 = |size: u32| ShaderOptions {
        wave64: false,
        workgroup_size: [size, 1, 1],
        target: Target { gfx: HostGfx::Gfx12, ..Target::default() },
        ..ShaderOptions::default()
    };
    let compile = |parts: &[&[u32]], size: u32| {
        let code: Vec<u32> = parts.iter().flat_map(|p| p.iter().copied()).chain([S_ENDPGM]).collect();
        let shader = translate_gfx10_to_spirv(&words_to_bytes(&code), &gfx12(size)).unwrap();
        raw_desc_flags(&shader.words)
    };
    let is_coherent = |(_, flags): &(u32, u32)| flags & RAW_DESC_FLAG_COHERENT != 0;

    // 1. No-LDS multi-wave barrier: buffer raw, formatted, and scalar loads/stores all get COHERENT.
    //    A formatted access by index is two ops: the card's strided one and the translated one.
    let calls = compile(&[&buf_store(false), &fmt_store(false), &barrier, &buf_load(false), &fmt_load(false), &sbuf_load(false)], 128);
    assert_eq!(calls.len(), 7);
    assert!(calls.iter().all(is_coherent), "expected all native buffer ops coherent: {calls:x?}");

    // 2. Single-wave or LDS compute without glc: none of the plain buffer ops get COHERENT.
    for (parts, size) in [
        (vec![&buf_store(false)[..], &fmt_store(false), &barrier, &buf_load(false), &fmt_load(false), &sbuf_load(false)], 32),
        (vec![&buf_store(false)[..], &lds, &barrier, &buf_load(false), &sbuf_load(false)], 128),
    ] {
        let calls = compile(&parts, size);
        assert!(calls.iter().all(|c| !is_coherent(c)), "unexpected COHERENT: {calls:x?}");
    }

    // 3. Explicit glc on single-wave shader propagates COHERENT to raw, formatted, scalar, and image ops
    //    (including image_load_mip switching to UAV_LOAD), but NOT image_atomic return-previous glc.
    let calls = compile(
        &[&buf_store(true), &buf_load(true), &fmt_store(true), &fmt_load(true), &sbuf_load(true),
          &img_store(true), &img_load(true), &img_store_mip(true), &img_load_mip(true), &img_atomic_add_rtn],
        32,
    );
    let ops: Vec<(u32, bool)> = calls.iter().map(|&(op, fl)| (op, fl & RAW_DESC_FLAG_COHERENT != 0)).collect();
    assert_eq!(
        ops,
        vec![
            (RADV_RAW_DESC_BUFFER_STORE, true),
            (RADV_RAW_DESC_BUFFER_LOAD, true),
            (RADV_RAW_DESC_BUFFER_STORE, true),
            (RADV_RAW_DESC_BUFFER_STORE, true),
            (RADV_RAW_DESC_BUFFER_LOAD, true),
            (RADV_RAW_DESC_BUFFER_LOAD, true),
            (RADV_RAW_DESC_BUFFER_LOAD, true),
            (RADV_RAW_DESC_UAV_STORE, true),
            (RADV_RAW_DESC_UAV_LOAD, true),
            (RADV_RAW_DESC_UAV_STORE, true),
            (RADV_RAW_DESC_UAV_LOAD, true),
            (RADV_RAW_DESC_UAV_ATOMIC, false),
        ]
    );

    // DLC without GLC also requires coherent loads, including formatted buffers; stores stay as they were.
    // On GFX12 each formatted access by index emits both the strided fast-path call and its fallback.
    let dlc = |[op, args]: [u32; 2]| [op | (1 << 15), args];
    let calls = compile(&[&dlc(buf_load(false)), &dlc(fmt_load(false)), &dlc(buf_store(false)), &dlc(fmt_store(false))], 32);
    assert_eq!(calls.iter().map(is_coherent).collect::<Vec<_>>(), [true, true, true, false, false, false]);

    // 4. Plain single-wave image_load_mip keeps RADV_RAW_DESC_FETCH without COHERENT.
    let calls = compile(&[&img_load_mip(false)], 32);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, RADV_RAW_DESC_FETCH);
    assert!(!is_coherent(&calls[0]));

    // 5. No-LDS multi-wave image barrier makes image_load/store/mip coherent (and image_load_mip
    //    uses UAV_LOAD), without forcing unrelated buffer loads coherent.
    let calls = compile(&[&img_store(false), &img_store_mip(false), &barrier, &img_load(false), &img_load_mip(false), &buf_load(false), &sbuf_load(false)], 128);
    let ops: Vec<(u32, bool)> = calls.iter().map(|&(op, fl)| (op, fl & RAW_DESC_FLAG_COHERENT != 0)).collect();
    assert_eq!(
        ops,
        vec![
            (RADV_RAW_DESC_UAV_STORE, true),
            (RADV_RAW_DESC_UAV_STORE, true),
            (RADV_RAW_DESC_UAV_LOAD, true),
            (RADV_RAW_DESC_UAV_LOAD, true),
            (RADV_RAW_DESC_BUFFER_LOAD, false),
            (RADV_RAW_DESC_BUFFER_LOAD, false),
        ]
    );

    // 6. Buffer-only barrier does not force unrelated image loads coherent.
    let calls = compile(&[&buf_store(false), &barrier, &buf_load(false), &img_load(false), &img_load_mip(false)], 128);
    let ops: Vec<(u32, bool)> = calls.iter().map(|&(op, fl)| (op, fl & RAW_DESC_FLAG_COHERENT != 0)).collect();
    assert_eq!(
        ops,
        vec![
            (RADV_RAW_DESC_BUFFER_STORE, true),
            (RADV_RAW_DESC_BUFFER_LOAD, true),
            (RADV_RAW_DESC_UAV_LOAD, false),
            (RADV_RAW_DESC_FETCH, false),
        ]
    );
}

fn translate_valu_gfx10_3(name: &str, mods: Mods) -> Vec<u32> {
    let inst = assemble(name, Some(Arg::V(0)), &[Arg::V(1), Arg::V(2), Arg::V(3)], mods).unwrap();
    let code = program(&[inst]);
    let opts = ShaderOptions {
        vgprs: 16,
        target: Target { gfx: HostGfx::Gfx10_3, ..Target::default() },
        harness: Some(Mode { trace: false, block: None, loads: None }),
        ..ShaderOptions::default()
    };
    let compiled = checked(&code, &opts);
    compiled.words
}

fn glsl_ops(words: &[u32]) -> Vec<u32> {
    find_ext_inst_word_counts(words, "GLSL.std.450")
        .into_iter()
        .map(|(op, _)| op)
        .collect()
}

fn half_conversions(words: &[u32]) -> (Vec<bool>, bool) {
    let insts = spirv_insts(words);
    let precise: BTreeSet<u32> = insts.iter().filter(|&&(op, args)| op == OP_DECORATE && args[1] == DEC_NO_CONTRACTION).map(|&(_, args)| args[0]).collect();
    let half = insts.iter().find(|&&(op, args)| op == OP_TYPE_FLOAT && args[1] == 16).map(|&(_, args)| args[0]);
    let converts = insts.iter().filter(|&&(op, args)| op == OP_F_CONVERT && Some(args[0]) == half).map(|&(_, args)| precise.contains(&args[1])).collect();
    let fmas = insts.iter().filter(|&&(op, args)| op == OP_EXT_INST && args[3] == GLSL_FMA).all(|&(_, args)| precise.contains(&args[1]));
    (converts, fmas)
}

#[test]
fn a_mixed_halfs_conversion_takes_no_f32_fma() {
    // The console rounds once: no f32 FMA before the conversion and no float step, so nothing may be contracted or folded.
    for name in ["v_fma_mixlo_f16", "v_fma_mixhi_f16"] {
        let words = translate_valu_gfx10_3(name, Mods::default());
        assert_eq!(half_conversions(&words).0, vec![true], "{name}");
        assert!(!glsl_ops(&words).contains(&GLSL_FMA), "{name}");
        let insts = spirv_insts(&words);
        let precise: BTreeSet<u32> = insts.iter().filter(|&&(op, args)| op == OP_DECORATE && args[1] == DEC_NO_CONTRACTION).map(|&(_, args)| args[0]).collect();
        assert!(!insts.iter().any(|&(op, _)| [OP_F_ADD, OP_F_SUB, OP_F_MUL].contains(&op)), "{name}");
        let converts: Vec<u32> = insts.iter().filter(|&&(op, _)| op == OP_F_CONVERT).map(|&(_, args)| args[1]).collect();
        assert!(converts.iter().all(|id| precise.contains(id)), "{name}");
        let doubles: Vec<u32> = insts.iter().filter(|&&(op, a)| op == OP_TYPE_FLOAT && a[1] == 64).map(|&(_, a)| a[0]).collect();
        assert!(!insts.iter().any(|&(op, a)| op != OP_TYPE_FLOAT && a.len() >= 2 && doubles.contains(&a[0])), "{name}: no double");
    }
    // Two instructions round twice: both stay precise.
    let two = program(&[
        asm("v_fma_f32", Some(Arg::V(4)), &[Arg::V(1), Arg::V(2), Arg::V(3)]),
        asm("v_cvt_f16_f32", Some(Arg::V(0)), &[Arg::V(4)]),
    ]);
    let options = ShaderOptions { vgprs: 16, target: Target { gfx: HostGfx::Gfx10_3, ..Target::default() }, harness: Some(Mode { trace: false, block: None, loads: None }), ..ShaderOptions::default() };
    let compiled = checked(&two, &options);
    assert_eq!(half_conversions(&compiled.words), (vec![true], true));
}

/// The first two tables are rows the RTX 4060 Ti got wrong, and one more tie behind a denormal.
/// Each row also runs with the rounding written at run time from a register, which the
/// translation picks from a variable.
#[test]
fn a_mixed_fma_to_a_half_rounds_the_exact_value_once() {
    use crate::harness::instructions::{Reference, Runs, Start};
    use Arg::V;
    const OUT: u64 = 0x2000_0000;
    const OLD: u32 = 0x5555_aaaa;
    // RADV without the mixed FMA, which rounds halves toward zero by the program's mode; NVIDIA,
    // where the translation rounds them toward zero itself; and a host without the mode whose
    // `PackHalf2x16` rounds toward zero.
    let hosts = [
        ("stock RADV", Target::default()),
        ("NVIDIA", Target { pack_half_not_rtz: true, rounds_halves_toward_zero: false, ..Target::default() }),
        ("no mode", Target { rounds_halves_toward_zero: false, ..Target::default() }),
    ];
    // A shader's shape, not its literals, decides whether it is valid.
    let mut validated = BTreeSet::new();
    let mut check = |rows: &[([u32; 3], bool, bool, u16)]| -> Vec<String> {
        let mut wrong = Vec::new();
        for (&(ops, toward_zero, clamp, half), at_run_time) in rows.iter().flat_map(|row| [(row, false), (row, true)]) {
            let float_mode = if toward_zero && !at_run_time { 0xCC } else { 0xC0 };
            // s_setreg_b32 hwreg(HW_REG_MODE, 2, 2), s4
            let mode = [s_mov(4, if toward_zero { 3 } else { 0 }), vec![assemble_setreg_from(4)]];
            for name in ["v_fma_mixlo_f16", "v_fma_mixhi_f16"] {
                let mut body = if at_run_time { mode.to_vec() } else { Vec::new() };
                body.extend([
                    v_mov(1, ops[0]),
                    v_mov(2, ops[1]),
                    v_mov(3, ops[2]),
                    v_mov(4, OLD),
                    assemble(name, Some(V(4)), &[V(1), V(2), V(3)], Mods { clamp, ..Mods::default() }).unwrap(),
                ]);
                let want = if name == "v_fma_mixhi_f16" { OLD & 0xffff | u32::from(half) << 16 } else { OLD & 0xffff_0000 | u32::from(half) };
                let reference = Reference.run(&program(&body), &Start { float_mode, ..Start::default() }).unwrap().v[4][0];
                assert_eq!(reference, want, "the interpreter's {name} of {ops:08x?}, toward zero {toward_zero}, clamp {clamp}, at run time {at_run_time}");
                body.push(address(5, OUT));
                body.push(vec![0xDC70_8000, 0x007D_0405]); // global_store_dword v[5:6], v4, off
                for (host, target) in &hosts {
                    let opts = ShaderOptions { float_mode, target: *target, ..ShaderOptions::default() };
                    let compiled = translate_gfx10_to_spirv(&program(&body), &opts).unwrap();
                    if validated.insert((*host, name, at_run_time, toward_zero, clamp)) {
                        assert_spirv_valid(&compiled.as_bytes());
                    }
                    let mut mem = HashMap::from([(OUT, 0xdead_beef)]);
                    let undefined = eval_spirv_lane0_traced(&compiled.words, &mut mem);
                    let got = mem[&OUT];
                    if got != want || !undefined.is_empty() {
                        let undefined = if undefined.is_empty() { "" } else { " (undefined)" };
                        wrong.push(format!("{host} {name} {ops:08x?} toward zero {toward_zero} clamp {clamp} at run time {at_run_time}: {got:#010x}{undefined}, interpreter {want:#010x}"));
                    }
                }
            }
        }
        wrong
    };
    // The f32 FMA drops 2^-48, and the conversion sees a tie. The third is past the tie only by
    // what the f64 sum drops. The last is one only once the denormal is flushed, which the host's
    // own `v_fma_mix*` would do and doubles need not.
    let ties = [
        ([0x3380_0000, 0x3380_0000, 0x3f80_1000], false, false, 0x3c01),
        ([0x3380_0000, 0xb380_0000, 0xbf80_1000], false, false, 0xbc01),
        ([0x3f80_1000, 0x3f80_0000, 0x1780_0000], false, false, 0x3c01),
        ([0x3f80_1000, 0x3f80_0000, 0x0000_0001], false, false, 0x3c00),
    ];
    assert_eq!(check(&ties), Vec::<String>::new());
    // The f32 FMA gives 65520 exactly, which is a tie to infinity, or overflows before the
    // conversion toward zero.
    let overflows = [
        ([0xbf80_0000, 0x477f_f000, 0x00ff_ffff], false, false, 0xfbff),
        ([0xd015_02f9, 0x00ff_ffff, 0x477f_f000], false, false, 0x7bff),
        ([0x8080_0000, 0x4380_0000, 0x477f_f000], false, false, 0x7bff),
        ([0x3380_0000, 0xc000_0000, 0x477f_f000], false, false, 0x7bff),
        ([0x7f7f_ffff, 0xbfc0_0000, 0x0040_0000], true, false, 0xfbff),
        ([0xff7f_ffff, 0x4b80_0001, 0xbf00_0000], true, false, 0xfbff),
    ];
    assert_eq!(check(&overflows), Vec::<String>::new());
    // Infinities, a product past f32's range, an exact sum, 1 - 2^-60 (in doubles, to nearest
    // the sum rounds away from the exact value, toward zero it does not), a zero, and clamped results.
    let edges = [
        ([0x3f80_0000, 0x3f80_0000, 0xa180_0000], false, false, 0x3c00),
        ([0x3f80_0000, 0x3f80_0000, 0xa180_0000], true, false, 0x3bff),
        ([0x7f80_0000, 0x3f80_0000, 0x0000_0000], false, false, 0x7c00),
        ([0xff80_0000, 0x3f80_0000, 0x0000_0000], true, false, 0xfc00),
        ([0x7f7f_ffff, 0x7f7f_ffff, 0x0000_0000], false, false, 0x7c00),
        ([0x7f7f_ffff, 0xff7f_ffff, 0x0000_0000], true, false, 0xfbff),
        ([0x3fc0_0000, 0x4000_0000, 0x3e80_0000], false, false, 0x4280),
        ([0x3f80_0000, 0xbf80_0000, 0x3f80_0000], true, false, 0x0000),
        ([0x3f80_0000, 0x3f80_0000, 0x3f80_0000], false, true, 0x3c00),
        ([0xbf80_0000, 0x3f80_0000, 0x0000_0000], false, true, 0x0000),
        ([0x3380_0000, 0x3380_0000, 0x3f00_1000], false, true, 0x3801),
    ];
    assert_eq!(check(&edges), Vec::<String>::new());
}

#[test]
fn v_cvt_pk_u8_f32_saturates_and_rounds_without_changing_the_other_bytes() {
    let op = asm("v_cvt_pk_u8_f32", Some(Arg::V(0)), &[Arg::V(1), Arg::V(2), Arg::V(3)]);
    let target = Target { gfx: HostGfx::Gfx10_3, ..Target::default() };
    for value in [f32::NAN, -2.0, 0.0, 126.5, 127.5, 255.0, 512.0] {
        for index in 0..4 {
            denormals::agrees("byte", &[value.to_bits(), index, 0x7654_3210], 1, std::slice::from_ref(&op), target);
        }
    }
}

#[test]
fn v_cubesc_and_v_cubetc_flip_sign_bitwise_to_preserve_subnormals() {
    for name in ["v_cubesc_f32", "v_cubetc_f32"] {
        for mods in [Mods::default(), Mods { abs: 0b010, neg: 0b101, ..Mods::default() }] {
            let words = translate_valu_gfx10_3(name, mods);
            let insts = spirv_insts(&words);
            let has_fneg = insts.iter().any(|&(op, _)| op == OP_F_NEGATE);
            let has_xor = insts.iter().any(|&(op, _)| op == OP_BITWISE_XOR);
            assert!(!has_fneg, "{name} must not emit OpFNegate (ACO lowers it to v_mul_f32 -1.0, flushing subnormals)");
            assert!(has_xor, "{name} must flip sign bits with OpBitwiseXor");
        }
    }
}

#[test]
fn v_cubema_f32_preserves_major_sign_and_normalizes_zero() {
    let op = asm("v_cubema_f32", Some(Arg::V(0)), &[Arg::V(1), Arg::V(2), Arg::V(3)]);
    let target = Target { gfx: HostGfx::Gfx10_3, ..Target::default() };
    for mut xyz in [[-0.0_f32; 3], [-3.0, 1.0, 2.0], [2.0, -2.0, 0.0]] {
        for _ in 0..3 {
            denormals::agrees("major axis", &xyz.map(f32::to_bits), 1, std::slice::from_ref(&op), target);
            xyz.rotate_left(1);
        }
    }
}

#[test]
fn half_packs_can_correct_a_driver_that_does_not_round_toward_zero() {
    const OUT: u32 = 0x2000_0000;
    // Just below 1.0: toward zero it is the half 0x3bff, to nearest 0x3c00.
    let program_of = |body: &[u32]| {
        let mut words = vec![0x7E04_02FF, 0x3F7F_FFFF]; // v_mov_b32 v2, 0x3f7fffff
        words.extend([0x7E00_02FF, OUT, 0x7E02_0280]); // v_mov_b32 v0, OUT; v_mov_b32 v1, 0
        words.extend_from_slice(body);
        words.extend([0xDC70_8000, 0x007D_0400, S_ENDPGM]); // global_store_dword v[0:1], v4, off
        words_to_bytes(&words)
    };
    let pkrtz = program_of(&[0xD52F_0004, 0x0002_0502]); // v_cvt_pkrtz_f16_f32 v4, v2, v2
    // One conversion to nearest and one toward zero: the program is not run in one mode by the
    // host, so the second packs.
    let under_mode = program_of(&[
        0x7E08_0280, // v_mov_b32 v4, 0
        0x7E08_1502, // v_cvt_f16_f32 v4, v2
        0xBFA4_000C, // s_round_mode 12: halves and doubles toward zero
        0x7E08_1502, // v_cvt_f16_f32 v4, v2
    ]);
    for (name, code, want) in [("v_cvt_pkrtz_f16_f32", pkrtz, 0x3BFF_3BFF), ("toward zero by mode", under_mode, 0x3BFF)] {
        let packs = |pack_half_not_rtz| {
            let options = ShaderOptions { target: Target { pack_half_not_rtz, ..Target::default() }, ..single_wave32() };
            let compiled = checked(&code, &options);
            let host_packs = spirv_ops(&compiled.words).filter(|&(op, a)| op == OP_EXT_INST && a.get(3) == Some(&GLSL_PACK_HALF_2X16)).count();
            let mut mem = HashMap::new();
            eval_spirv_lane0(&compiled.words, &mut mem);
            (host_packs > 0, mem[&u64::from(OUT)])
        };
        assert_eq!(packs(false), (true, want), "{name}: the host's pack rounds toward zero");
        assert_eq!(packs(true), (false, want), "{name}: the translation rounds toward zero without the host's pack");
    }
}

/// An f32 and its half toward zero, at the edges of each kind of half.
const HALVES_TOWARD_ZERO: &[(u32, u32)] = &[
    (0x477f_e000, 0x7bff), // 65504, the largest half
    (0x477f_efff, 0x7bff),
    (0x477f_f000, 0x7bff), // 65520, which rounds to infinity to nearest
    (0x4780_0000, 0x7bff),
    (0x7f7f_ffff, 0x7bff),
    (0xc77f_f000, 0xfbff),
    (0x7f80_0000, 0x7c00),
    (0xff80_0000, 0xfc00),
    (0x3f7f_ffff, 0x3bff), // just below 1.0, which it rounds to to nearest
    (0x3f80_0000, 0x3c00),
    (0x3f80_0001, 0x3c00),
    (0xbf7f_ffff, 0xbbff),
    (0x4049_0fdb, 0x4248),
    (0x387f_ffff, 0x03ff), // just below the smallest normal half
    (0x3880_0000, 0x0400), // the smallest normal half
    (0xb87f_ffff, 0x83ff),
    (0x3380_0000, 0x0001), // the smallest half
    (0x337f_ffff, 0x0000),
    (0x33c0_0000, 0x0001),
    (0xb380_0000, 0x8001),
    (0x0000_0001, 0x0000), // f32 denormals
    (0x807f_ffff, 0x8000),
    (0x0000_0000, 0x0000),
    (0x8000_0000, 0x8000),
    (0x7fc0_0000, 0x7e00), // NaNs keep their sign and the top of their payload
    (0xffc0_0000, 0xfe00),
    (0x7f80_0001, 0x7e00),
    (0x7fa0_0000, 0x7f00),
    (0xffff_ffff, 0xffff),
];

/// What one conversion program, translated for a host whose `PackHalf2x16` does not round toward
/// zero, stores for `inputs` in v2 and v3, with neither `PackHalf2x16` nor `UnpackHalf2x16` in it:
/// NVIDIA folds the pair, so the result may not depend on either.
fn stored_toward_zero(convert: &[Vec<u32>], inputs: [u32; 2], float_mode: u8) -> u32 {
    const OUT: u64 = 0x2000_0000;
    let mut words = vec![
        v_mov(2, inputs[0]),
        v_mov(3, inputs[1]),
        v_mov(4, 0),
    ];
    words.extend_from_slice(convert);
    words.push(v_mov(0, OUT as u32));
    words.push(v_mov(1, 0));
    words.push(vec![0xDC70_8000, 0x007D_0400]); // global_store_dword v[0:1], v4, off
    let target = Target { pack_half_not_rtz: true, rounds_halves_toward_zero: false, ..Target::default() };
    let options = ShaderOptions { float_mode, target, ..single_wave32() };
    let compiled = checked(&program(&words), &options);
    let halves = spirv_ops(&compiled.words).filter(|&(op, a)| op == OP_EXT_INST && matches!(a.get(3), Some(&GLSL_PACK_HALF_2X16 | &GLSL_UNPACK_HALF_2X16))).count();
    assert_eq!(halves, 0, "the conversion packs or unpacks halves");
    let mut mem = HashMap::from([(OUT, 0xdead_beef)]);
    eval_spirv_lane0(&compiled.words, &mut mem);
    mem[&OUT]
}

#[test]
fn halves_toward_zero_are_worked_out_on_the_f32_bits() {
    use crate::harness::instructions::{Model, rows};
    let Some(Model::V2(model)) = rows().into_iter().find(|r| r.name == "v_cvt_pkrtz_f16_f32").map(|r| r.model) else {
        panic!("v_cvt_pkrtz_f16_f32 has a two-operand model");
    };
    let pkrtz = [asm("v_cvt_pkrtz_f16_f32", Some(Arg::V(4)), &[Arg::V(2), Arg::V(3)])];
    // 0xCC: halves toward zero from the header, which this host cannot be asked for.
    let convert = [asm("v_cvt_f16_f32", Some(Arg::V(4)), &[Arg::V(2)])];
    let n = HALVES_TOWARD_ZERO.len();
    let mut wrong = Vec::new();
    for (k, &(x, low)) in HALVES_TOWARD_ZERO.iter().enumerate() {
        let (y, high) = HALVES_TOWARD_ZERO[(k + 7) % n];
        let want = low | high << 16;
        assert_eq!(model(x, y), want, "the table leaves the model at ({x:#010x}, {y:#010x})");
        let packed = stored_toward_zero(&pkrtz, [x, y], 0xC0);
        if packed != want {
            wrong.push(format!("v_cvt_pkrtz_f16_f32 ({x:#010x}, {y:#010x}) gives {packed:#010x}, wants {want:#010x}"));
        }
        let narrowed = stored_toward_zero(&convert, [x, 0], 0xCC);
        if narrowed != low {
            wrong.push(format!("v_cvt_f16_f32 toward zero ({x:#010x}) gives {narrowed:#010x}, wants {low:#06x}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_program_starts_in_its_headers_half_rounding() {
    let store = [0xDC70_8000, 0x007D_0400, S_ENDPGM]; // global_store_dword v[0:1], v4, off
    let convert = [&[0x7E08_1502][..], &store].concat(); // v_cvt_f16_f32 v4, v2
    let add = [&asm("v_add_f16", Some(Arg::V(4)), &[Arg::V(2), Arg::V(3)])[..], &store].concat();
    let from_integer = [&asm("v_cvt_f16_u16", Some(Arg::V(4)), &[Arg::V(2)])[..], &store].concat();
    let on = |code: &[u32], float_mode: u8, host_rounds_halves_toward_zero: bool| {
        let options = ShaderOptions { float_mode, target: Target { rounds_halves_toward_zero: host_rounds_halves_toward_zero, ..Target::default() }, ..single_wave32() };
        let compiled = checked(&words_to_bytes(code), &options);
        let insts = spirv_insts(&compiled.words);
        let toward_zero: Vec<u32> = insts.iter().filter(|&&(op, a)| op == OP_EXECUTION_MODE && a[1] == EXEC_MODE_ROUNDING_MODE_RTZ).map(|&(_, a)| a[2]).collect();
        assert_eq!(!toward_zero.is_empty(), insts.iter().any(|&(op, a)| op == OP_CAPABILITY && a[0] == CAP_ROUNDING_MODE_RTZ));
        let constant = |id: u32| insts.iter().find(|&&(op, a)| op == OP_CONSTANT && a[1] == id).map(|&(_, a)| a[2]);
        let packs = insts.iter().any(|&(op, a)| op == OP_EXT_INST && a.get(3) == Some(&GLSL_PACK_HALF_2X16));
        let modes: Vec<u32> = insts
            .iter()
            .filter(|&&(op, a)| op == OP_I_EQUAL && constant(a[3]) == Some(3))
            .filter_map(|&(_, a)| insts.iter().find(|&&(op, l)| op == OP_LOAD && l[1] == a[2]).map(|&(_, l)| l[2]))
            .filter_map(|var| insts.iter().find(|&&(op, v)| op == OP_VARIABLE && v[1] == var && v.len() == 4).and_then(|&(_, v)| constant(v[3])))
            .collect();
        (toward_zero, packs, modes)
    };
    let start = |code: &[u32], float_mode: u8| on(code, float_mode, true);
    // A host that cannot round halves toward zero for a program is asked for no mode: the
    // conversion packs toward zero itself, the field being known there from the header's start.
    assert_eq!(on(&convert, 0xCC, false), (vec![], true, vec![]));
    assert_eq!(on(&convert, 0xC0, false), (vec![], false, vec![]));
    for code in [&convert, &add, &from_integer] {
        assert_eq!(start(code, 0xC0), (vec![], false, vec![]));
        // 0xCC, as 2,356 of the title's programs carry: the host rounds halves, and doubles with
        // them, toward zero from the first instruction to the last, arithmetic included.
        assert_eq!(start(code, 0xCC), (vec![16, 64], false, vec![]));
    }
    let then_nearest = [&[0xBFA4_0000][..], &convert].concat(); // s_round_mode 0
    let then_zero = [&[0xBA80_0881, 3][..], &add].concat(); // s_setreg_imm32_b32 hwreg(HW_REG_MODE, 2, 2), 3
    for float_mode in [0xC0, 0xCC] {
        assert_eq!(start(&then_nearest, float_mode), (vec![], false, vec![]));
        assert_eq!(start(&then_zero, float_mode), (vec![16, 64], false, vec![]));
    }
    let both = [&[0x7E08_1502, 0xBFA4_000C][..], &convert].concat(); // v_cvt_f16_f32, s_round_mode 12, v_cvt_f16_f32
    assert_eq!(start(&both, 0xC0), (vec![], true, vec![]));
    let both = [&[0x7E08_1502, 0xBFA4_0000][..], &convert].concat();
    assert_eq!(start(&both, 0xCC), (vec![], true, vec![]));
    let mix = |name| asm(name, Some(Arg::V(4)), &[Arg::V(1), Arg::V(2), Arg::V(3)]);
    let fma = asm("v_fma_f16", Some(Arg::V(4)), &[Arg::V(1), Arg::V(2), Arg::V(3)]);
    for under in [&add[..add.len() - store.len()], &from_integer[..from_integer.len() - store.len()], &mix("v_fma_mixlo_f16"), &mix("v_fma_mixhi_f16"), &fma] {
        let both = [&[0xBA80_0881, 3][..], under, &[0xBA80_0881, 0], &convert].concat();
        let (widths, _, changes) = start(&both, 0xC0);
        assert!(widths.is_empty() && changes.is_empty());
    }
    let unknown = [&[assemble_setreg_from(4)][..], &convert].concat();
    assert_eq!(start(&unknown, 0xC0), (vec![], true, vec![0]));
    assert_eq!(start(&unknown, 0xCC), (vec![], true, vec![3]));
}

#[test]
fn the_half_rounding_field_is_followed_through_constant_writes() {
    use super::{HalfRounding, half_rounding, rounds_by_mode};
    for name in ["v_add_f16", "v_mul_f16", "v_fma_f16", "v_cvt_f16_u16", "v_cvt_f16_i16", "v_cvt_f16_f32", "v_fma_mixlo_f16", "v_pk_fma_f16", "v_rcp_f16", "v_add_f64", "v_cvt_f64_i32", "v_interp_p2_f16", "v_ldexp_f16"] {
        assert!(rounds_by_mode(name), "{name}");
    }
    for name in ["v_interp_p1ll_f16", "v_pack_b32_f16", "v_add_f32", "v_cvt_u16_f16", "v_cvt_f32_f16", "v_cvt_pkrtz_f16_f32", "v_cmp_lt_f16", "v_min_f16", "v_pk_max_f16", "v_med3_f16", "v_floor_f16", "v_trunc_f64", "v_frexp_mant_f16", "v_cvt_i32_f64", "v_add_u16"] {
        assert!(!rounds_by_mode(name), "{name}");
    }
    let add = asm("v_add_f16", Some(Arg::V(4)), &[Arg::V(2), Arg::V(3)]);
    let of = |before: &[u32], float_mode: u8| {
        let code = [before, &add[..], &[S_ENDPGM]].concat();
        half_rounding(&words_to_bytes(&code), true, float_mode).unwrap()
    };
    let left = |at: usize| HalfRounding::Kept { left: vec![(at, "v_add_f16")] };
    assert_eq!(of(&[], 0xC0), HalfRounding::Nearest);
    assert_eq!(of(&[], 0xCC), HalfRounding::TowardZero);
    // hwreg(HW_REG_MODE, 2, 2): both bits of the field.
    assert_eq!(of(&[0xBA80_0881, 3], 0xC0), HalfRounding::TowardZero);
    assert_eq!(of(&[0xBA80_0881, 0], 0xCC), HalfRounding::Nearest);
    // hwreg(HW_REG_MODE, 0, 4): the single rounding with it, the field in bits 2-3 of the value.
    assert_eq!(of(&[0xBA80_1801, 0xC], 0xC0), HalfRounding::TowardZero);
    // hwreg(HW_REG_MODE, 3, 1): one bit of the two, the other kept. 0 then 2: not a mode the
    // translation runs the program in.
    assert_eq!(of(&[0xBA80_00C1, 1], 0xC0), left(8));
    // hwreg(HW_REG_MODE, 4, 4): the denormal modes, not the field.
    assert_eq!(of(&[0xBA80_1901, 0], 0xCC), HalfRounding::TowardZero);
    // Another hardware register.
    assert_eq!(of(&[0xBA80_0882, 3], 0xC0), HalfRounding::Nearest);
    // The field written, then written back before the half result.
    assert_eq!(of(&[0xBFA4_000C, 0xBFA4_0000], 0xC0), HalfRounding::Nearest);
    // s_setreg_b32 hwreg(HW_REG_MODE, 2, 2), s4: a value the code does not show.
    let from_register = assemble_setreg_from(4);
    assert_eq!(of(&[from_register], 0xCC), HalfRounding::Kept { left: vec![] });
    let rsq = asm("v_rsq_f16", Some(Arg::V(4)), &[Arg::V(2)]);
    let code = [&[0xBA80_0881, 3][..], &rsq, &[0xBA80_0881, 0], &add, &[S_ENDPGM]].concat();
    assert_eq!(half_rounding(&words_to_bytes(&code), true, 0xC0).unwrap(), HalfRounding::Kept { left: vec![(8, "v_rsq_f16")] });
}

/// `s_setreg_b32 hwreg(HW_REG_MODE, 2, 2), s<reg>`.
fn assemble_setreg_from(reg: u32) -> u32 {
    0xB980_0881 | reg << 16
}

#[test]
fn integer_buffer_atomics_take_the_cards_own_instruction_on_gfx12() {
    // buffer_atomic_OP v1, v0, s[4:7], 0 offen glc (cmpswap: v[1:2])
    let atomic = |op: u32| words_to_bytes(&[0xE000_5000 | op << 18, 0x8001_0100, S_ENDPGM]);
    let native = |code: &[u8], host_gfx| {
        let opts = ShaderOptions { target: Target { gfx: host_gfx, ..Target::default() }, ..ShaderOptions::default() };
        let shader = translate_gfx10_to_spirv(code, &opts).unwrap();
        let calls = find_ext_inst_word_counts(&shader.words, RADV_RAW_DESC_EXT_NAME);
        (calls, shader.uses_raw_desc, spirv_insts(&shader.words).iter().any(|(op, _)| (OP_ATOMIC_EXCHANGE..=OP_ATOMIC_XOR).contains(op)))
    };
    for host in [HostGfx::Gfx10_3, HostGfx::Gfx12] {
        for op in [0x32, 0x36, 0x3b] {
            assert_eq!(native(&atomic(op), host), (vec![(RADV_RAW_DESC_BUFFER_ATOMIC, 12)], true, false), "{host:?} opcode {op:#x}");
        }
        assert_eq!(native(&atomic(0x31), host), (vec![(RADV_RAW_DESC_BUFFER_ATOMIC, 13)], true, false), "{host:?} cmpswap");
    }
    assert_eq!(native(&atomic(0x32), HostGfx::Gfx11), (vec![], false, true));
    for op in [0x34, 0x3c, 0x52] {
        let (calls, raw, spirv_atomic) = native(&atomic(op), HostGfx::Gfx12);
        assert!(calls.is_empty() && !raw, "opcode {op:#x} stays on the translation's atomic: {calls:?}");
        assert!(spirv_atomic || op == 0x34, "opcode {op:#x}");
    }
}

fn has_u64_constant(words: &[u32], value: u64) -> bool {
    spirv_insts(words)
        .iter()
        .any(|(op, a)| *op == OP_CONSTANT && a.len() == 4 && u64::from(a[2]) | u64::from(a[3]) << 32 == value)
}

#[test]
fn inline_const_248_uses_isa_bit_pattern_for_64bit_and_32bit() {
    use crate::harness::instructions::{Reference, Runs, Start};

    const EXPECTED_F64_BITS: u64 = 0x3fc4_5f30_6dc9_c882;
    const WRONG_F64_BITS: u64 = 0x3fc4_5f30_6dc9_c883;
    const EXPECTED_F32_BITS: u32 = 0x3e22_f983;

    let mov64 = asm("s_mov_b64", Some(Arg::S(0)), &[Arg::Code(248)]);
    let mov32 = asm("v_mov_b32", Some(Arg::V(0)), &[Arg::Code(248)]);
    let code = program(&[mov64, mov32]);

    let end = Reference.run(&code, &Start::default()).unwrap();
    let got_f64 = u64::from(end.s[0][0]) | (u64::from(end.s[0][1]) << 32);
    assert_eq!(got_f64, EXPECTED_F64_BITS, "exec 64-bit inline const 248");
    assert_eq!(end.v[0][0], EXPECTED_F32_BITS, "exec 32-bit inline const 248");

    let compiled = checked(&code, &ShaderOptions::default());
    assert!(has_u64_constant(&compiled.words, EXPECTED_F64_BITS), "SPIR-V missing 64-bit inline const 248 {EXPECTED_F64_BITS:#018x}");
    assert!(!has_u64_constant(&compiled.words, WRONG_F64_BITS), "SPIR-V emitted wrong 64-bit inline const 248 {WRONG_F64_BITS:#018x}");
    let f32_constant = spirv_ops(&compiled.words).any(|(op, a)| op == OP_CONSTANT && a.len() == 3 && a[2] == EXPECTED_F32_BITS);
    assert!(f32_constant, "SPIR-V missing 32-bit inline const 248 {EXPECTED_F32_BITS:#010x}");
}

#[test]
fn packed_image_lod_queries_unpack_each_coordinate_pair() {
    let op_count = |dim: u32, a16: bool, is_lod: bool| {
        let query = if is_lod { 0xf180_0100 } else { 0xf038_0100 };
        let code = words_to_bytes(&[
            query | dim << 3,
            (u32::from(a16) << 30) | 0x0000_0102,
            0xf800_180f, 0x0101_0101, S_ENDPGM,
        ]);
        let options = ShaderOptions { stage: ShaderStage::Pixel, ..ShaderOptions::default() };
        let module = translate_gfx10_to_spirv(&code, &options).unwrap();
        spirv_insts(&module.words).iter()
            .filter(|&&(op, operands)| op == OP_EXT_INST && operands[3] == GLSL_UNPACK_HALF_2X16)
            .count()
    };
    assert_eq!(op_count(1, false, true), 0); // Two separate float coordinates.
    assert_eq!(op_count(1, true, true), 1); // 2D packed into one word.
    assert_eq!(op_count(3, true, true), 2); // Cube address spans two words.
    assert_eq!(op_count(1, true, false), 0); // RESINFO takes an integer mip level.
}

#[test]
fn the_harness_rounds_a_half_interpolation_as_the_reference_does() {
    // RADV's PackHalf2x16 rounds toward zero, as the lane-0 evaluator's does: a harness that leaned on it
    // differed from the reference by one bit in 1446 of the title's pixel programs on an RX 7900 XTX.
    use crate::harness::instructions::{Reference, Runs, Start};
    use crate::harness::{PUSH_BUDGET, PUSH_DWORDS, PUSH_IN, PUSH_OUT};
    use Arg::{Code, V};
    const IN: u64 = 0x1000_0000;
    const OUT: u64 = 0x3000_0000;
    let mut wrong = Vec::new();
    for (float_mode, rounding) in [(0xC0, "nearest"), (0xCC, "toward zero")] {
        for coord in [0x3e80_0000u32, 0x3f00_0000, 0x3f40_0000, 0x3f80_0000, 0x4000_0000, 0x4040_0000, 0xbf00_0000, 0x3dcc_cccd] {
            for high in [false, true] {
                let body = program(&[
                    v_mov(1, coord),
                    v_mov(2, 0x3c00),
                    v_mov(4, 0x5555_aaaa),
                    assemble("v_interp_p2_f16", Some(V(4)), &[Code(0x2), V(1), V(2)], Mods { opsel: if high { 8 } else { 0 }, ..Mods::default() }).unwrap(),
                ]);
                let want = Reference.run(&body, &Start { float_mode, ..Start::default() }).unwrap().v[4][0];
                let opts = ShaderOptions {
                    vgprs: 16,
                    float_mode,
                    harness: Some(Mode { trace: false, block: None, loads: None }),
                    ..ShaderOptions::default()
                };
                let compiled = checked(&body, &opts);
                let layout = crate::harness::Layout::of(&crate::gfx10::exec::Program::new(&body, true).unwrap().with_vgprs(16));
                let mut push = vec![0u32; PUSH_DWORDS as usize];
                push[PUSH_IN as usize] = IN as u32;
                push[PUSH_OUT as usize] = OUT as u32;
                push[PUSH_BUDGET as usize] = 1 << 20;
                // exec, the first sgprs of the input, all on.
                let mut mem: HashMap<u64, u32> = (0..layout.in_dwords() as u64).map(|i| (IN + 4 * i, if i < 2 { u32::MAX } else { 0 })).collect();
                eval_spirv_lane0_traced_with_push(&compiled.words, &push, &mut mem);
                let at = layout.sgprs.len() + 1 + layout.vgprs.iter().position(|&r| r == 4).unwrap();
                let got = mem[&(OUT + 4 * at as u64)];
                if got != want {
                    wrong.push(format!("{rounding} coord {coord:#010x} high {high}: {got:#010x}, interpreter {want:#010x}"));
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

#[test]
fn explicit_mixed_half_fma_requires_driver_support() {
    use Arg::V;
    let code = program(&[
        asm("v_fma_f32", Some(V(0)), &[V(1), V(2), V(3)]),
        asm("v_fma_mixlo_f16", Some(V(4)), &[V(1), V(2), V(3)]),
        assemble("v_fma_mixhi_f16", Some(V(5)), &[V(1), V(2), V(3)], Mods { clamp: true, ..Mods::default() }).unwrap(),
    ]);
    let opts = ShaderOptions {
        harness: Some(Mode { trace: false, block: None, loads: None }),
        ..single_wave32()
    };
    let fallback = translate_gfx10_to_spirv(&code, &opts).unwrap();
    let native = translate_gfx10_to_spirv(&code, &ShaderOptions { target: Target { native_mix_f16: true, ..opts.target }, ..opts.clone() }).unwrap();
    let valid = checked(&code, &ShaderOptions {
        target: Target { native_mix_f16: true, ..opts.target }, strip_custom_ext_for_validation: true, ..opts
    });
    assert!(find_ext_inst_word_counts(&fallback.words, RADV_ALU_EXT_NAME).is_empty());
    assert_eq!(find_ext_inst_word_counts(&native.words, RADV_ALU_EXT_NAME), [(RADV_ALU_MIX_F16, 8), (RADV_ALU_MIX_F16 + 2, 8)]);
    assert!(find_ext_inst_word_counts(&valid.words, RADV_ALU_EXT_NAME).is_empty());
}

#[test]
fn the_turns_function_is_called_once_per_instruction_and_leaves_a_written_register_as_it_was() {
    // Where the host's compiler has no turns, the first `v_sin` / `v_cos` writes the module's
    // `turns` function. A register written before it (`v5` here) must still hold its value
    // after it, so writing the function must not disturb the entry function under it.
    use Arg::V;
    let code = program(&[
        v_mov(5, 0x3F80_0000),
        asm("v_sin_f32", Some(V(0)), &[V(4)]),
        asm("v_cos_f32", Some(V(1)), &[V(5)]),
        v_mov(2, 0x2000_0000),
        v_mov(3, 0),
        vec![0xDC70_8000, 0x007D_0502], // global_store_dword v[2:3], v5, off
    ]);
    let opts = ShaderOptions {
        target: Target { turns: false, ..Target::default() },
        strip_custom_ext_for_validation: true,
        ..single_wave32()
    };
    let lowered = checked(&code, &opts);
    let mut mem = HashMap::new();
    eval_spirv_lane0_traced(&lowered.words, &mut mem);
    assert_eq!(mem[&0x2000_0000], 0x3F80_0000, "v5 as written before the call");
}

#[test]
fn turns_are_radvs_instructions_only_where_the_hosts_compiler_has_them() {
    use Arg::V;
    let code = program(&[
        asm("v_sin_f32", Some(V(0)), &[V(4)]),
        asm("v_cos_f32", Some(V(1)), &[V(4)]),
        asm("v_sin_f16", Some(V(2)), &[V(4)]),
        asm("v_cos_f16", Some(V(3)), &[V(4)]),
    ]);
    let opts = ShaderOptions {
        harness: Some(Mode { trace: false, block: None, loads: None }),
        ..single_wave32()
    };
    let native = translate_gfx10_to_spirv(&code, &opts).unwrap();
    assert_eq!(
        find_ext_inst_word_counts(&native.words, RADV_ALU_EXT_NAME),
        [(RADV_ALU_SIN_TURNS, 6), (RADV_ALU_COS_TURNS, 6), (RADV_ALU_SIN_TURNS, 6), (RADV_ALU_COS_TURNS, 6)]
    );
    // Without them each is 32-bit double-single arithmetic on an angle rounded to its whole turns
    // once, to subtract them, through no `Sin` or `Cos` of the host's, and nothing of it is contracted.
    let lowered = translate_gfx10_to_spirv(&code, &ShaderOptions { target: Target { turns: false, ..opts.target }, ..opts.clone() }).unwrap();
    assert!(find_ext_inst_word_counts(&lowered.words, RADV_ALU_EXT_NAME).is_empty());
    let host = find_ext_inst_word_counts(&lowered.words, "GLSL.std.450");
    let count = |inst| host.iter().filter(|&&(found, _)| found == inst).count();
    assert_eq!((count(GLSL_ROUND_EVEN), count(GLSL_SIN), count(GLSL_COS)), (4, 0, 0));
    let plain = translate_gfx10_to_spirv(&program(&[]), &ShaderOptions { target: Target { turns: false, ..opts.target }, ..opts }).unwrap();
    let insts = |words: &[u32], which: &[u32]| spirv_insts(words).iter().filter(|(op, _)| which.contains(op)).count();
    let arithmetic = insts(&lowered.words, &[OP_F_ADD, OP_F_SUB, OP_F_MUL, OP_F_CONVERT])
        - insts(&plain.words, &[OP_F_ADD, OP_F_SUB, OP_F_MUL, OP_F_CONVERT])
        + count(GLSL_FMA);
    let uncontracted = |words: &[u32]| spirv_insts(words).iter().filter(|(op, operands)| *op == OP_DECORATE && operands[1] == DEC_NO_CONTRACTION).count();
    assert_eq!(uncontracted(&lowered.words) - uncontracted(&plain.words), arithmetic);
    assert_spirv_valid(&lowered.as_bytes());
}

#[test]
fn a_gfx11_host_flushes_mixed_fma_denormals_in_software_unless_told_its_hardware_does() {
    use Arg::V;
    // One select per f32 operand is the software flush; a half operand has none.
    let selects = |host_gfx, gfx11_mix_flushes_denormals, opsel_hi| {
        let code = program(&[assemble("v_fma_mix_f32", Some(V(0)), &[V(1), V(2), V(3)], Mods { opsel_hi, ..Mods::default() }).unwrap()]);
        let words = translate_gfx10_to_spirv(&code, &ShaderOptions {
            target: Target { gfx: host_gfx, gfx11_mix_flushes_denormals, ..Target::default() },
            harness: Some(Mode { trace: false, block: None, loads: None }),
            ..single_wave32()
        }).unwrap().words;
        spirv_insts(&words).iter().filter(|&&(op, _)| op == OP_SELECT).count()
    };
    for (opsel_hi, f32_operands) in [(0u8, 3), (0b101, 1), (0b111, 0)] {
        let told = selects(HostGfx::Gfx11, true, opsel_hi);
        assert_eq!(selects(HostGfx::Gfx11, false, opsel_hi), told + f32_operands, "GFX11.5 and GFX11.7: opsel_hi={opsel_hi:#b}");
        // The option is a GFX11 host's alone: the others never flush in software.
        for host in [HostGfx::Gfx10_1, HostGfx::Gfx10_3, HostGfx::Gfx12] {
            assert_eq!(selects(host, false, opsel_hi), told, "{host:?}: opsel_hi={opsel_hi:#b}");
            assert_eq!(selects(host, true, opsel_hi), told, "{host:?}: opsel_hi={opsel_hi:#b}");
        }
    }
}

#[test]
fn f32_to_integer_is_one_radv_instruction_where_the_host_has_it() {
    use Arg::V;
    let code = program(&[
        asm("v_cvt_i32_f32", Some(V(0)), &[V(1)]),
        asm("v_cvt_u32_f32", Some(V(2)), &[V(1)]),
    ]);
    let opts = ShaderOptions { target: Target { f2i_sat: true, ..Target::default() }, ..ShaderOptions::default() };
    let words = |opts: &ShaderOptions| translate_gfx10_to_spirv(&code, opts).unwrap();
    let converts = |module: &[u32]| spirv_insts(module).iter().filter(|&&(op, _)| op == OP_CONVERT_F_TO_S || op == OP_CONVERT_F_TO_U).count();
    let native = words(&opts).words;
    assert_eq!(find_ext_inst_word_counts(&native, RADV_ALU_EXT_NAME), [(RADV_ALU_F2I32_SAT, 6), (RADV_ALU_F2U32_SAT, 6)]);
    assert_eq!(converts(&native), 0);
    for other in [
        ShaderOptions { target: Target::default(), ..opts.clone() },
        ShaderOptions { strip_custom_ext_for_validation: true, ..opts.clone() },
    ] {
        let module = words(&other);
        assert!(find_ext_inst_word_counts(&module.words, RADV_ALU_EXT_NAME).is_empty());
        assert_eq!(converts(&module.words), 2);
    }
}

#[test]
fn absolute_values_are_selects_where_the_hosts_compiler_drops_sabs() {
    // NVIDIA's compiler left an all-zero instruction for one `SAbs`, and the card stopped on it (Xid 13).
    use Arg::{S, V};
    const OUT: u64 = 0x2000_0000;
    let scalar = |name: &str, srcs: &[u32]| {
        let args: Vec<Arg> = (0..srcs.len() as u8).map(|k| S(2 + k)).collect();
        let mut words: Vec<Vec<u32>> = srcs.iter().enumerate().map(|(k, &x)| s_mov(2 + k as u8, x)).collect();
        words.push(asm(name, Some(S(8)), &args));
        words.push(asm("v_mov_b32", Some(V(4)), &[S(8)]));
        words
    };
    let vector = |name: &str, srcs: [u32; 3]| {
        let mut words: Vec<Vec<u32>> = srcs.iter().enumerate().map(|(k, &x)| v_mov(5 + k as u8, x)).collect();
        words.push(asm(name, Some(V(4)), &[V(5), V(6), V(7)]));
        words
    };
    let cases = [
        (scalar("s_abs_i32", &[0xffff_fff9]), 7),
        (scalar("s_abs_i32", &[0x8000_0000]), 0x8000_0000),
        (scalar("s_abs_i32", &[5]), 5),
        (scalar("s_absdiff_i32", &[3, 10]), 7),
        (scalar("s_absdiff_i32", &[0xffff_fffb, 4]), 9),
        (vector("v_sad_u16", [0x0003_0010, 0x0007_0001, 100]), 119),
        (vector("v_sad_u8", [0x0102_0304, 0x0403_0201, 1]), 9),
        (vector("v_msad_u8", [0x0002_0304, 0x0403_0201, 0]), 5),
    ];
    let sabs = |words: &[u32]| glsl_ops(words).iter().filter(|&&op| op == GLSL_S_ABS).count();
    for (body, want) in cases {
        let mut words = body.clone();
        words.push(v_mov(0, OUT as u32));
        words.push(v_mov(1, 0));
        words.push(vec![0xDC70_8000, 0x007D_0400]); // global_store_dword v[0:1], v4, off
        for (abs_as_select, sabs_left) in [(true, false), (false, true)] {
            let target = Target { abs_as_select, ..Target::default() };
            let options = ShaderOptions { target, ..single_wave32() };
            let compiled = checked(&program(&words), &options);
            assert_eq!(sabs(&compiled.words) > 0, sabs_left, "{body:x?} abs_as_select={abs_as_select}");
            // The test evaluator has no `SAbs`: the values are checked where the selects stand in for it.
            if abs_as_select {
                let mut mem = HashMap::from([(OUT, 0xdead_beef)]);
                eval_spirv_lane0(&compiled.words, &mut mem);
                assert_eq!(mem[&OUT], want, "{body:x?}");
            }
        }
    }
}

#[test]
fn per_vertex_p2_follows_a_change_of_half_rounding() {
    // Both P2s take explicit J and accumulator operands, not a linked pair
    // with P1. Keep both exports so neither rounding mode can be dropped.
    let code = program(&[
        vec![0x7e00_02f3],
        vec![0x7e02_02ff, 0x3280_0000],
        vec![0x7e04_02ff, 0xcafe_0000],
        vec![0x7e06_02ff, 0xcafe_0000],
        vec![0xd75a_0002, 0x0402_0200], // v_interp_p2_f16 v2, v1, attr0.x, v0
        vec![0xba80_0881, 3], // s_setreg_imm32_b32 hwreg(HW_REG_MODE, 2, 2), 3
        vec![0xd75a_0003, 0x0402_0200], // v_interp_p2_f16 v3, v1, attr0.x, v0
        vec![0xf800_180f, 0x0200_0302], // exp mrt0 v2, v3, v0, v2 done vm
    ]);
    let opts = ShaderOptions {
        stage: ShaderStage::Pixel,
        wave64: false,
        target: Target { native_mix_f16: true, ..Target::default() },
        float_mode: 0xc0,
        ..ShaderOptions::default()
    };
    let native = translate_gfx10_to_spirv(&code, &opts).unwrap();
    assert_eq!(
        find_ext_inst_word_counts(&native.words, RADV_ALU_EXT_NAME),
        [(RADV_ALU_MIX_F16, 8), (RADV_ALU_MIX_F16 + 1, 8)],
    );
    let portable = translate_gfx10_to_spirv(
        &code,
        &ShaderOptions { strip_custom_ext_for_validation: true, ..opts },
    ).unwrap();
    assert!(find_ext_inst_word_counts(&portable.words, RADV_ALU_EXT_NAME).is_empty());
    assert_spirv_valid(&portable.as_bytes());
}

/// f32 arithmetic is IEEE single precision, round to nearest even, with `Fma` fused as the
/// AMD host does it; group operations act as one lane where every lane agrees. Refuses a module
/// that stores a value the host may give differently (`Value::undefined`): rather than pick an
/// answer for the driver.
fn eval_spirv_lane0(words: &[u32], mem: &mut HashMap<u64, u32>) {
    eval_spirv_lane0_with_push(words, &[], mem);
}

fn eval_spirv_lane0_with_push(words: &[u32], push: &[u32], mem: &mut HashMap<u64, u32>) {
    simt::lane_zero(words, push, 0, mem).defined();
}

fn eval_spirv_lane0_traced(words: &[u32], mem: &mut HashMap<u64, u32>) -> BTreeSet<u64> {
    eval_spirv_lane0_traced_with_push(words, &[], mem)
}

fn eval_spirv_lane0_traced_with_push(words: &[u32], push: &[u32], mem: &mut HashMap<u64, u32>) -> BTreeSet<u64> {
    simt::lane_zero(words, push, 0, mem).undefined
}

struct Bytes<'a>(u64, &'a [u8]);

impl crate::gfx10::exec::Host for Bytes<'_> {
    fn read(&mut self, addr: u64, out: &mut [u8]) -> bool {
        let Some(offset) = addr.checked_sub(self.0) else { return false };
        let Some(bytes) = self.1.get(offset as usize..).and_then(|b| b.get(..out.len())) else {
            return false;
        };
        out.copy_from_slice(bytes);
        true
    }
}

#[test]
fn mubuf_mode0_bounds_exclude_soffset() {
    const BASE: u64 = 0x1000_0000;
    const OUT: u64 = 0x2000_0000;

    struct Case {
        label: &'static str,
        oob: u32,
        stride: u32,
        records: u32,
        soffset: u32,
        idxen: bool,
        offen: bool,
        vindex: u32,
        voffset: u32,
        offset: u16,
        expected: [u32; 2],
    }

    // Native GFX1036 measurements for raw buffer_load_dwordx2.
    let cases = [
        Case { label: "row1 mode0 imm 0", oob: 0, stride: 16, records: 4, soffset: 32, idxen: false, offen: false, vindex: 0, voffset: 0, offset: 0, expected: [0x5eed_0020, 0x5eed_0024] },
        Case { label: "row2 mode0 imm 12", oob: 0, stride: 16, records: 4, soffset: 32, idxen: false, offen: false, vindex: 0, voffset: 0, offset: 12, expected: [0x5eed_002c, 0x0000_0000] },
        Case { label: "row3 mode0 imm 16", oob: 0, stride: 16, records: 4, soffset: 32, idxen: false, offen: false, vindex: 0, voffset: 0, offset: 16, expected: [0x0000_0000, 0x0000_0000] },
        Case { label: "row4 mode0 voffset 12", oob: 0, stride: 16, records: 4, soffset: 32, idxen: false, offen: true, vindex: 0, voffset: 12, offset: 0, expected: [0x5eed_002c, 0x0000_0000] },
        Case { label: "row5 mode0 voffset 12 index 1", oob: 0, stride: 16, records: 4, soffset: 32, idxen: true, offen: true, vindex: 1, voffset: 12, offset: 0, expected: [0x5eed_003c, 0x0000_0000] },
        Case { label: "row6a mode0 voffset 12 index 4", oob: 0, stride: 16, records: 4, soffset: 32, idxen: true, offen: true, vindex: 4, voffset: 12, offset: 0, expected: [0x0000_0000, 0x0000_0000] },
        Case { label: "row6b mode0 zero records no index", oob: 0, stride: 16, records: 0, soffset: 32, idxen: false, offen: true, vindex: 0, voffset: 12, offset: 0, expected: [0x0000_0000, 0x0000_0000] },
        Case { label: "row7 mode3 extent 36 imm 0", oob: 3, stride: 0, records: 36, soffset: 32, idxen: false, offen: false, vindex: 0, voffset: 0, offset: 0, expected: [0x5eed_0020, 0x0000_0000] },
        // Not measured on the card: keeps this path consistent with the interpreter when the
        // mode-0 offset wraps. How the card bounds a wrapped dword is open.
        Case { label: "offline mode0 voffset wraps", oob: 0, stride: 16, records: 4, soffset: 4, idxen: false, offen: true, vindex: 0, voffset: 0xffff_fffc, offset: 0, expected: [0x0000_0000, 0x0000_0000] },
    ];

    let data: Vec<_> = (0..256u32).step_by(4).map(|off| 0x5eed_0000 | off).collect();
    let bytes = words_to_bytes(&data);
    for wave64 in [false, true] {
        for case in &cases {
            let w1_desc = ((BASE >> 32) as u32 & 0xFFFF) | ((case.stride & 0x3FFF) << 16);
            let load_w0 = 0xE034_0000
                | (u32::from(case.idxen) << 13)
                | (u32::from(case.offen) << 12)
                | u32::from(case.offset & 0x0FFF);
            let load_w1 = (10u32 << 24) | (1u32 << 16) | (4u32 << 8) | 2u32;

            let mut insns = vec![
                s_mov(4, BASE as u32),
                s_mov(5, w1_desc),
                s_mov(6, case.records),
                s_mov(7, case.oob << 28),
                s_mov(10, case.soffset),
                v_mov(4, 0xdead_beef),
                v_mov(5, 0xdead_beef),
            ];
            let index = case.idxen.then_some(case.vindex);
            insns.extend(index.into_iter().chain(case.offen.then_some(case.voffset)).zip(2..).map(|(x, r)| v_mov(r, x)));
            insns.push(vec![load_w0, load_w1]);
            let gfx = Program::new(&program(&insns), wave64).unwrap();
            let end = console(&gfx, &mut Bytes(BASE, &bytes), |_| {});
            let loaded = [end.v[4][0], end.v[5][0]];
            assert_eq!(loaded, case.expected, "GFX10 {}, wave64={wave64}", case.label);

            insns.extend([address(0, OUT), global_store(0, 4, 0), global_store(0, 5, 4)]);

            let code = program(&insns);
            let opts = ShaderOptions { wave64, workgroup_size: [if wave64 { 64 } else { 32 }, 1, 1], full_buffers: true, ..ShaderOptions::default() };
            let compiled = checked(&code, &opts);

            let mut mem: HashMap<_, _> = data.iter().enumerate()
                .map(|(i, &value)| (BASE + i as u64 * 4, value))
                .collect();
            mem.insert(OUT, 0xdead_beef);
            mem.insert(OUT + 4, 0xdead_beef);
            eval_spirv_lane0(&compiled.words, &mut mem);
            let got = [mem[&OUT], mem[&(OUT + 4)]];
            assert_eq!(got, case.expected, "SPIR-V {}, wave64={wave64}", case.label);
        }
    }
}

#[test]
fn lane_and_relative_writes_of_a_shared_vgpr_reach_its_row() {
    use Arg::{Lit, S, V};
    const OUT: u64 = 0x2000_0000;
    // Wave64 with 32 VGPRs in the header: v32 and v33 are shared registers.
    let body = [
        s_mov(0, 0x1234),
        asm("v_writelane_b32", Some(V(32)), &[S(0), Lit(0)]),
        s_mov(124, 1),
        v_mov(1, 0x55),
        asm("v_movreld_b32", Some(V(32)), &[V(1)]), // v33
        asm("v_movrels_b32", Some(V(2)), &[V(32)]), // v33
        asm("v_mov_b32", Some(V(3)), &[V(33)]),
        asm("v_mov_b32", Some(V(4)), &[V(32)]),
    ];

    let end = console(&Program::new(&program(&body), true).unwrap().with_vgprs(32), &mut Words(&[]), |_| {});
    let expected = [end.v[4][0], end.v[2][0], end.v[3][0]];
    assert_eq!(expected, [0x1234, 0x55, 0x55], "the interpreter's lane 0");

    let mut insns = body.to_vec();
    insns.extend([address(5, OUT), global_store(5, 4, 0), global_store(5, 2, 4), global_store(5, 3, 8)]);
    let opts = ShaderOptions { vgprs: 32, ..ShaderOptions::default() };
    let compiled = checked(&program(&insns), &opts);
    let mut mem: HashMap<u64, u32> = (0..3).map(|k| (OUT + 4 * k, 0xdead_beef)).collect();
    eval_spirv_lane0(&compiled.words, &mut mem);
    let got = [mem[&OUT], mem[&(OUT + 4)], mem[&(OUT + 8)]];
    assert_eq!(got, expected, "v32 after v_writelane_b32, v33 by v_movrels_b32 and by name, after v_movreld_b32");
}

#[test]
fn floor_and_round_conversions_agree_with_the_interpreter() {
    use crate::harness::instructions::{Reference, Runs, Start};
    const OUT: u64 = 0x2000_0000;

    let inputs: &[u32] = &[
        // RX 6750 XT words, through the interpreter's tests: rpi of 8588465.0 and -8460305.0 is
        // the integer itself; both conversions take a NaN to the end of its sign.
        0x4b03_0cb1, 0xcb01_1811, 0x7fc0_0000, 0xffc1_2345,
        0x7f80_0001, 0xff80_0001, 0x7f80_0000, 0xff80_0000, 0x7f7f_ffff, 0xff7f_ffff,
        // 2^31 - 2^7, 2^31, 2^31 + 2^8, and their negatives.
        0x4eff_ffff, 0x4f00_0000, 0x4f00_0001, 0xceff_ffff, 0xcf00_0000, 0xcf00_0001,
        0x0000_0001, 0x8000_0001, 0x007f_ffff, 0x807f_ffff, 0x0000_0000, 0x8000_0000,
        // x + 0.5 not exact in single precision: 8388609.0, 0.49999997, and their negatives.
        0x4b00_0001, 0xcb00_0001, 0x3eff_ffff, 0xbeff_ffff,
        // 8388607.5, 16777215.0, -2^-30, -0.50000006, 1.9999999, and their mirror images.
        0x4aff_ffff, 0xcaff_ffff, 0x4b7f_ffff, 0xcb7f_ffff, 0xb080_0000, 0x3080_0000,
        0xbf00_0001, 0x3f00_0001, 0x3fff_ffff, 0xbfff_ffff,
        0x3f00_0000, 0xbf00_0000, 0x3fc0_0000, 0xbfc0_0000, 0x4020_0000, 0xc020_0000,
        0x3f80_0000, 0xbf80_0000,
    ];
    let forms = [
        ("v_cvt_rpi_i32_f32", Mods::default()),
        ("v_cvt_flr_i32_f32", Mods::default()),
        ("v_cvt_rpi_i32_f32", Mods { neg: 1, ..Mods::default() }),
        ("v_cvt_flr_i32_f32", Mods { neg: 1, ..Mods::default() }),
        ("v_cvt_rpi_i32_f32", Mods { abs: 1, ..Mods::default() }),
        ("v_cvt_flr_i32_f32", Mods { abs: 1, ..Mods::default() }),
    ];

    for (name, mods) in forms {
        let convert = assemble(name, Some(Arg::V(0)), &[Arg::V(1)], mods).unwrap();
        let mut lanes = [0; 64];
        lanes[..inputs.len()].copy_from_slice(inputs);
        let start = Start { v: vec![(1, lanes)], ..Start::default() };
        let expected = Reference.run(&program(std::slice::from_ref(&convert)), &start).unwrap().v[0];

        for (lane, &x) in inputs.iter().enumerate() {
            let code = program(&[
                v_mov(1, x),
                convert.clone(),
                address(2, OUT),
                vec![0xDC70_8000, 0x007D_0002], // global_store_dword v[2:3], v0, off
            ]);
            let opts = ShaderOptions::default();
            let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
            if lane == 0 {
                assert_spirv_valid(&compiled.as_bytes());
            }
            let mut mem = HashMap::from([(OUT, 0xdead_beef)]);
            eval_spirv_lane0(&compiled.words, &mut mem);
            let (got, want) = (mem[&OUT], expected[lane]);
            assert!(got == want, "{name} (neg {}, abs {}) of {x:#010x}: translated {got:#010x}, interpreter {want:#010x}", mods.neg, mods.abs);
        }
    }
}

/// `d16_hi_x` is held to the interpreter's half, but in the high half with the low half kept, as
/// RDNA2 does it (`d16_hi_x_loads_keep_the_low_half_as_rdna2`): the interpreter writes the low half.
#[test]
fn d16_formatted_loads_narrow_as_the_interpreter() {
    use crate::gfx10::exec::{APPROX, OPAQUE};
    // Every numeric type, and every element layout once.
    let formats = [1, 2, 3, 4, 5, 6, 13, 22, 29, 36, 38, 45, 50, 61, 64, 71, 74, 77];
    const BASE: u64 = 0x1000_0000;
    const OUT: u64 = 0x2000_0000;
    let values: [u32; 52] = [
        // Measured on GFX1036: 32_FLOAT, 16_FLOAT, 16_USCALED, 32_UINT, 32_SINT.
        0x7c00_fc00, 0x477f_ff00, 0xfdfb, 0xfdff, 0xffff, 0x0001_0000, 0x0000_8000, 0x7fff, 0x477f,
        0x7f80_0001, 0xff80_0001, 0x7fa0_0000, 0xffbf_e000, 0x7fc0_0000, 0xffc0_0001, 0x7c01, 0xfc01, 0x7e00, 0xfe00, 0x7d55,
        0x7f80_0000, 0xff80_0000, 0x7c00, 0xfc00,
        0x477f_e000, 0x477f_e100, 0x477f_efff, 0x477f_f000, 0x4780_0000, 0xc77f_f000,
        0x3380_0000, 0x3340_0000, 0x3800_0000, 0x387f_e000, 0x0001, 0x03ff, 0x8001, 0x0000_0001, 0x807f_ffff,
        0x3f80_3000, 0x3eaa_aaab, 0xbf9f_ffff, 0x4049_0fdb,
        0x8000, 0xffff_ffff, 0x8000_0000, 0xffff_8000, 0xffff_7fff, 0x0001_7fff, 0x7fff_ffff, 0x0000_0000, 0x3c00,
    ];
    // MUBUF by index through s[4:7] into v[4:7]; opcode bit 7 is the first word's bit 25. MTBUF's
    // opcode bit 3 is the second word's bit 21, its format the first word's bits 19-25.
    let mubuf = |op: u32| vec![0xe000_2000 | (op & 0x7f) << 18 | (op >> 7) << 25, 0x8001_0400];
    let mtbuf = |op: u32, format: u32| vec![0xe800_2000 | (op & 7) << 16 | format << 19, 0x8001_0400 | (op >> 3) << 21];
    let loads: [(&str, u32, usize); 9] = [
        ("buffer_load_format_d16_x", 0x80, 1),
        ("buffer_load_format_d16_xy", 0x81, 2),
        ("buffer_load_format_d16_xyz", 0x82, 3),
        ("buffer_load_format_d16_xyzw", 0x83, 4),
        ("buffer_load_format_d16_hi_x", 0x26, 1),
        ("tbuffer_load_format_d16_x", 8, 1),
        ("tbuffer_load_format_d16_xy", 9, 2),
        ("tbuffer_load_format_d16_xyz", 10, 3),
        ("tbuffer_load_format_d16_xyzw", 11, 4),
    ];
    let held = |r: usize| 0xbeef_0000 | (0x1111 * (r as u32 + 1));
    let mut compared = 0;
    for format in formats {
        let entry = super::mem::gfx10_format_entry(format);
        let widths: [u32; 4] = std::array::from_fn(|c| entry >> (6 * c) & 63);
        let bytes = widths.iter().sum::<u32>() / 8;
        for (records, swizzle) in [(1u32, [4u32, 5, 6, 7]), (0, [4, 5, 6, 1])] {
            let dst_sel = swizzle.iter().enumerate().fold(0, |bits, (c, s)| bits | s << (3 * c));
            let vsharp = [BASE as u32, (BASE >> 32) as u32 | bytes << 16, records, dst_sel | format << 12 | 1 << 24];
            for (name, op, n) in loads {
                let load = if name.starts_with('t') { mtbuf(op, format) } else { mubuf(op) };
                let p = Program::new(&program(std::slice::from_ref(&load)), false).unwrap();
                let mut insns = vec![];
                for (r, w) in vsharp.iter().enumerate() {
                    insns.push(s_mov(4 + r as u8, *w));
                }
                insns.push(v_mov(0, 0));
                for r in 0..4 {
                    insns.push(v_mov(4 + r as u8, held(r)));
                }
                insns.push(address(2, OUT));
                insns.push(load);
                for r in 0..2u32 {
                    // global_store_dword v[2:3], v(4 + r), off offset:4r
                    insns.push(vec![0xDC70_8000 | (4 * r), 0x007D_0402 | (r << 8)]);
                }
                let opts = ShaderOptions { workgroup_size: [32, 1, 1], full_buffers: true, ..ShaderOptions::default() };
                let compiled = translate_gfx10_to_spirv(&program(&insns), &opts).unwrap();
                // Out of range the element is not read, and UNORM and SNORM channels the interpreter
                // marks APPROX: one row will do. Rows a narrow format makes alike run once.
                let rows = if records == 0 || matches!(entry >> 24 & 7, 0 | 1) { 1 } else { values.len() };
                let mut seen = BTreeSet::new();
                for row in 0..rows {
                    let channel = |c: usize| values[(row + c) % values.len()];
                    let mut element = 0u128;
                    let mut bit = 0;
                    for (c, &w) in widths.iter().enumerate() {
                        element |= u128::from(channel(c) & if w >= 32 { u32::MAX } else { (1 << w) - 1 }) << bit;
                        bit += w;
                    }
                    if !seen.insert(element) {
                        continue;
                    }
                    let memory = element.to_le_bytes();
                    let mut mem = HashMap::with_capacity(10);
                    for k in 0..8 {
                        mem.insert(BASE + 4 * k, (element.checked_shr(32 * k as u32).unwrap_or(0)) as u32);
                    }
                    eval_spirv_lane0(&compiled.words, &mut mem);

                    let end = console(&p, &mut Bytes(BASE, &memory[..bytes as usize]), |w| {
                        w.s[usize::from(EXEC)] = 1;
                        w.s[4..8].copy_from_slice(&vsharp);
                        (0..4).for_each(|r| w.v[4 + r][0] = held(r));
                    });
                    for r in 0..n.div_ceil(2) {
                        if end.vt[4 + r][0] & (APPROX | OPAQUE) != 0 {
                            continue;
                        }
                        compared += 1;
                        let (got, want) = (mem[&(OUT + 4 * r as u64)], end.v[4 + r][0]);
                        assert_eq!(
                            got, want,
                            "format {format} {name} records {records} v{}, channels {:08x} {:08x}",
                            4 + r, channel(2 * r), channel(2 * r + 1)
                        );
                    }
                }
            }
        }
    }
    assert!(compared > 2_000, "only {compared} registers compared");
}

/// `buffer_load_format_d16_hi_x` on RDNA2 (GFX1036, wave32 and wave64 alike): the half goes
/// to the destination's high half, narrowed as the other `d16` loads, and its low half (seeded
/// 0x1234) is kept. The full translation and the interpreter give these words.
#[test]
fn d16_hi_x_loads_keep_the_low_half_as_rdna2() {
    const BASE: u64 = 0x1000_0000;
    const OUT: u64 = 0x2000_0000;
    for (format, element, card) in [(13u32, 0xfdfb_u32, 0xfdfb_1234_u32), (22, 0x477f_ff00, 0x7bff_1234), (20, 0x0001_0000, 0xffff_1234)] {
        let bytes = if format == 13 { 2 } else { 4 };
        let vsharp = [BASE as u32, (BASE >> 32) as u32 | bytes << 16, 1, 0xfac | format << 12 | 1 << 24];
        // buffer_load_format_d16_hi_x v4, v0, s[4:7], 0 idxen
        let load = vec![0xe000_2000 | (0x26 << 18), 0x8001_0400];
        let mut insns = vec![];
        for (r, w) in vsharp.iter().enumerate() {
            insns.push(s_mov(4 + r as u8, *w));
        }
        insns.push(v_mov(0, 0));
        insns.push(v_mov(4, 0xbeef_1234));
        insns.extend([address(2, OUT), load.clone(), global_store(2, 4, 0)]);
        let opts = ShaderOptions { workgroup_size: [32, 1, 1], full_buffers: true, ..ShaderOptions::default() };
        let compiled = translate_gfx10_to_spirv(&program(&insns), &opts).unwrap();
        let mut mem = HashMap::from([(BASE, element), (BASE + 4, 0)]);
        eval_spirv_lane0(&compiled.words, &mut mem);
        assert_eq!(mem[&OUT], card, "format {format} element {element:08x}: translated {:08x}, RDNA2 {card:08x}", mem[&OUT]);

        let p = Program::new(&program(&[load]), false).unwrap();
        let data = element.to_le_bytes();
        let end = console(&p, &mut Bytes(BASE, &data[..bytes as usize]), |w| {
            w.s[4..8].copy_from_slice(&vsharp);
            w.v[4][0] = 0xbeef_1234;
        });
        assert_eq!(end.v[4][0], card, "format {format}: the interpreter's word");
    }
}

#[test]
fn s_sethalt_preserves_state_and_falls_through() {
    const OUT: u64 = 0x2000_0000;
    for imm in [0u32, 1u32] {
        for eq in [true, false] {
            let rhs = if eq { 0x1122_3344 } else { 0x1122_3345 };
            let insns = vec![
                s_mov(4, 0x1122_3344),
                s_mov(5, rhs),
                s_mov(6, 0x0000_0055),
                asm("s_cmp_eq_u32", None, &[Arg::S(4), Arg::S(5)]),
                v_mov(4, 0x0010_0001),
                vec![0xBF8D_0000 | (imm & 0xFFFF)], // s_sethalt imm
                asm("s_cselect_b32", Some(Arg::S(7)), &[Arg::S(4), Arg::S(6)]),
                asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::S(7), Arg::V(4)]),
                address(2, OUT),
                global_store(2, 4, 0),
            ];
            let code = program(&insns);
            let prog = Program::new(&code, false).unwrap();

            let opts = single_wave32();
            let compiled = checked(&code, &opts);
            let mut mem = HashMap::new();
            eval_spirv_lane0(&compiled.words, &mut mem);

            let end = console(&prog, &mut Words(&[]), |_| {});
            let want = (if eq { 0x1122_3344_u32 } else { 0x0000_0055_u32 }).wrapping_add(0x0010_0001);
            assert_eq!(end.scc, eq, "interpreter scc across s_sethalt {imm} eq={eq}");
            assert_eq!(end.v[4][0], want, "interpreter v4 s_sethalt {imm} eq={eq}");
            assert_eq!(mem.get(&OUT).copied(), Some(want), "translated s_sethalt {imm} eq={eq}");
        }
    }
}

#[test]
fn v_add_f32_abs_omod_matches_interpreter() {
    const OUT: u64 = 0x2000_0000;
    let pairs: &[(u32, u32)] = &[
        ((-1.5f32).to_bits(), (-2.25f32).to_bits()),
        ((-3.0f32).to_bits(), 1.25f32.to_bits()),
        (0.5f32.to_bits(), (-4.0f32).to_bits()),
        ((-0.0f32).to_bits(), (-0.0f32).to_bits()),
        (f32::NEG_INFINITY.to_bits(), 1.0f32.to_bits()),
        ((f32::MAX * 0.6).to_bits(), (-(f32::MAX * 0.6)).to_bits()),
    ];

    for abs in [1u8, 2, 3] {
        for omod in [1u8, 2, 3] {
            let add = assemble("v_add_f32", Some(Arg::V(4)), &[Arg::V(0), Arg::V(1)], Mods { abs, omod, ..Mods::default() }).unwrap();
            for (pair, &(a, b)) in pairs.iter().enumerate() {
                let insns = vec![
                    v_mov(0, a),
                    v_mov(1, b),
                    add.clone(),
                    address(2, OUT),
                    global_store(2, 4, 0),
                ];
                let code = program(&insns);
                let prog = Program::new(&code, false).unwrap();

                let opts = single_wave32();
                let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
                if pair == 0 {
                    assert_spirv_valid(&compiled.as_bytes());
                }
                let mut mem = HashMap::new();
                eval_spirv_lane0(&compiled.words, &mut mem);

                let want = console(&prog, &mut Words(&[]), |_| {}).v[4][0];
                let got = mem[&OUT];
                let same = got == want || f32::from_bits(want).is_nan() && f32::from_bits(got).is_nan();
                assert!(same, "abs={abs} omod={omod} ({a:#010x}, {b:#010x}): translated {got:#010x}, interpreter {want:#010x}");
            }
        }
    }
}

#[test]
fn image_1d_ops_emit_raw_desc_dim_1d_with_single_coord() {
    // (name, mimg w0 with dim=0, mimg w1, expected RADV.raw_desc ext opcode)
    let cases: &[(&str, u32, u32, u32)] = &[
        ("image_load", 0xF000_0F00, 0x0000_0400, RADV_RAW_DESC_UAV_LOAD),
        ("image_store", 0xF020_0F00, 0x0000_0400, RADV_RAW_DESC_UAV_STORE),
        ("image_sample_lz", 0xF09C_0F00, 0x0040_0400, RADV_RAW_DESC_SAMPLE),
        ("image_get_resinfo", 0xF038_0F00, 0x0000_0400, RADV_RAW_DESC_QUERY),
    ];

    for &(expected_name, w0, w1, expected_ext_op) in cases {
        let code = words_to_bytes(&[w0, w1, S_ENDPGM]);
        let opts = ShaderOptions::default();
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        let matching_flags: Vec<u32> = raw_desc_flags(&compiled.words).into_iter().filter(|&(op, _)| op == expected_ext_op).map(|(_, flags)| flags).collect();
        assert_eq!(matching_flags.len(), 1, "{expected_name}: expected one RADV.raw_desc op");
        assert_eq!(
            matching_flags[0] & 0xF,
            RAW_DESC_DIM_1D,
            "{expected_name}: RADV.raw_desc dim must be RAW_DESC_DIM_1D"
        );

        checked(&code, &ShaderOptions { strip_custom_ext_for_validation: true, ..opts });
    }

    let a16_code = words_to_bytes(&[0xF09C_0F00, 0x4040_0400, S_ENDPGM]);
    let a16_mod = translate_gfx10_to_spirv(&a16_code, &ShaderOptions::default())
    .unwrap();
    let unpack_count = spirv_insts(&a16_mod.words)
        .iter()
        .filter(|&&(op, ops)| op == OP_EXT_INST && ops[3] == GLSL_UNPACK_HALF_2X16)
        .count();
    assert_eq!(unpack_count, 1, "1D a16 sample unpacks one half coordinate");
}

#[test]
fn card_check_lowers_native_buffer_accesses_both_ways() {
    const RING: u64 = 0x1e_0000_0000;
    let mubuf = |op: u32, by_index: bool| vec![0xE000_0000 | (op & 0x7f) << 18 | (op >> 7) << 25 | if by_index { 1 << 13 } else { 1 << 12 }, 0x8001_0400];
    let rows: [(&str, Vec<u32>); 9] = [
        ("buffer_load_dwordx4", mubuf(0x0e, false)),
        ("buffer_store_dwordx4", mubuf(0x1e, false)),
        ("buffer_load_format_xyzw", mubuf(0x03, true)),
        ("buffer_store_format_xyzw", mubuf(0x07, true)),
        ("buffer_load_format_d16_xyzw", mubuf(0x83, true)),
        ("buffer_store_format_d16_xy", mubuf(0x85, true)),
        // tbuffer_load_format_xy, 32_UINT.
        ("tbuffer_load_format_xy", vec![0xE800_0000 | (20 << 19) | (1 << 16) | (1 << 13), 0x8001_0400]),
        // s_buffer_load_dwordx4 s[8:11], s[4:7], null.
        ("s_buffer_load_dwordx4", vec![0xF400_0000 | (0x0a << 18) | (8 << 6) | 2, 0xFA00_0000]),
        // buffer_load_dword under an EXEC the program sets.
        ("exec, buffer_load_dword", [vec![0xBEFE_040A], mubuf(0x0c, false)].concat()),
    ];
    let gfx12 = ShaderOptions { target: Target { gfx: HostGfx::Gfx12, ..Target::default() }, ..ShaderOptions::default() };
    let census = |words: &[u32]| {
        let insts = spirv_insts(words);
        let count = |op| insts.iter().filter(|(o, _)| *o == op).count();
        let ring = insts.iter().any(|(op, args)| *op == OP_CONSTANT && args[2..] == [RING as u32, (RING >> 32) as u32]);
        (find_ext_inst_word_counts(words, RADV_RAW_DESC_EXT_NAME).len(), count(OP_ATOMIC_I_ADD), count(OP_CONVERT_U_TO_PTR), ring)
    };
    for (name, words) in rows {
        let code = words_to_bytes(&[words, vec![S_ENDPGM]].concat());
        let off = translate_gfx10_to_spirv(&code, &gfx12).unwrap().words;
        let idle = ShaderOptions { card_check_program: 7, card_check_takes: true, ..gfx12.clone() };
        assert_eq!(translate_gfx10_to_spirv(&code, &idle).unwrap().words, off, "{name}: the check's other options alone change the module");
        let (card_off, atomics_off, pointers_off, ring_off) = census(&off);
        assert!(card_off >= 1 && atomics_off == 0 && !ring_off, "{name}: off, {card_off} card instructions, {atomics_off} atomics, ring {ring_off}");
        for takes in [false, true] {
            let opts = ShaderOptions { card_check: Some(RING), card_check_program: 7, card_check_takes: takes, ..gfx12.clone() };
            // Not through `spirv-val`, which refuses `RADV.raw_desc`: the card tests build these.
            let on = translate_gfx10_to_spirv(&code, &opts).unwrap();
            let (card, atomics, pointers, ring) = census(&on.words);
            assert_eq!(card, card_off, "{name} (takes {takes}): the card's instructions");
            assert_eq!(atomics, 1, "{name} (takes {takes}): one record site");
            assert!(ring, "{name} (takes {takes}): the ring's address");
            assert!(pointers > pointers_off + 1, "{name} (takes {takes}): {pointers} pointers against {pointers_off}");
        }
    }
}

mod denormals;
mod memory_forms;
mod merged_flow;
mod merged_seeded;
mod mesh_stream;
mod nan_conversions;
#[cfg(feature = "op-tally")]
mod op_tally;
mod packed;
mod ray_nodes;
mod register_models;
pub(super) mod simt;
mod typed_norm_loads;
mod w64_reduce;
mod wave64;
mod wave_plan;

#[test]
fn native_s_buffer_load_folds_a_known_soffset_and_passes_a_dynamic_one() {
    // s_buffer_load_dword s20, s[12:15], 0x10  (soffset = null = 0x7d -> 0xFA00_0010)
    // s_buffer_load_dword s21, s[12:15], 0x20  (soffset = null = 0x7d -> 0xFA00_0020)
    // s_buffer_load_dword s22, s[12:15], s4 offset:0x10 (soffset = s4 = 0x04 -> 0x0800_0010)
    let code = [
        0xF420_0506, 0xFA00_0010,
        0xF420_0546, 0xFA00_0020,
        0xF420_0586, 0x0800_0010,
        S_ENDPGM,
    ];
    let opts = ShaderOptions { workgroup_size: [32, 1, 1], target: Target { gfx: HostGfx::Gfx12, ..Target::default() }, ..ShaderOptions::default() };
    let compiled = translate_gfx10_to_spirv(&words_to_bytes(&code), &opts).unwrap();
    let consts: HashMap<u32, u32> = spirv_insts(&compiled.words)
        .into_iter()
        .filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3)
        .map(|(_, a)| (a[1], a[2]))
        .collect();
    let loads: Vec<(u32, Option<u32>, Option<u32>)> = spirv_insts(&compiled.words)
        .into_iter()
        .filter(|(op, a)| *op == OP_EXT_INST && a.len() >= 10 && a[3] == RADV_RAW_DESC_BUFFER_LOAD)
        // args after ext+opcode: [flags(4), desc(5), voff(6), soff(7), index(8), base(9)]
        .map(|(_, a)| (a[5], consts.get(&a[7]).copied(), consts.get(&a[9]).copied()))
        .collect();
    assert_eq!(loads.len(), 3);
    // A known soffset folds into the load's offset; a dynamic one goes to the card beside the immediate.
    let offs: Vec<(Option<u32>, Option<u32>)> = loads.iter().map(|&(_, s, b)| (s, b)).collect();
    assert_eq!(offs, vec![(Some(0x10), Some(0)), (Some(0x20), Some(0)), (None, Some(0x10))]);

    checked(&words_to_bytes(&code), &ShaderOptions { strip_custom_ext_for_validation: true, ..opts });
}

/// The words of each region, from its address on.
fn words_at(regions: &[(u64, &[u32])]) -> Vec<(u64, u32)> {
    regions.iter().flat_map(|&(at, words)| words.iter().enumerate().map(move |(k, &w)| (at + 4 * k as u64, w))).collect()
}

/// `s[first..first + n]` stored at `out` on, through `v4` and `v[2:3]`.
fn store_sgprs(first: u16, n: u32, out: u64) -> Vec<Vec<u32>> {
    let mut insns = vec![address(2, out)];
    for k in 0..n {
        insns.extend([asm("v_mov_b32", Some(Arg::V(4)), &[Arg::Code(first + k as u16)]), global_store(2, 4, 4 * k)]);
    }
    insns
}

#[test]
fn sbuffer_loads_match_the_interpreter_across_vsharp_rewrites() {
    const BASE_A: u64 = 0x5000_0000;
    const BASE_B: u64 = 0x5000_1000;
    const OUT: u64 = 0x5000_2000;

    let data_a: [u32; 32] = std::array::from_fn(|i| 0xA000_0000 + i as u32);
    let data_b: [u32; 32] = std::array::from_fn(|i| 0xB000_0000 + i as u32);

    let sbuf = |op: u32, sdata: u8, sbase: u8, soff_code: u8, imm: u32| -> Vec<u32> {
        vec![
            0xF400_0000 | (op << 18) | (u32::from(sdata) << 6) | u32::from(sbase >> 1),
            (u32::from(soff_code) << 25) | (imm & 0x001F_FFFF),
        ]
    };

    let struct_code = program(&[
        sbuf(8, 20, 12, 125, 0x04),
        sbuf(8, 21, 12, 4, 0x00),
        sbuf(9, 22, 12, 4, 0x00),
        sbuf(9, 24, 12, 4, 0x10),
        vec![0x8004_8404], // s_add_u32 s4, s4, 4
        sbuf(9, 26, 12, 4, 0x00),
        vec![0x800C_900C], // s_add_u32 s12, s12, 16
        sbuf(8, 28, 12, 125, 0x00),
    ]);
    for host_gfx in [HostGfx::Gfx10_3, HostGfx::Gfx12] {
        let opts = ShaderOptions { workgroup_size: [32, 1, 1], target: Target { gfx: host_gfx, ..Target::default() }, ..ShaderOptions::default() };
        translate_gfx10_to_spirv(&struct_code, &opts).unwrap();
        checked(&struct_code, &ShaderOptions { strip_custom_ext_for_validation: true, ..opts });
    }

    let mut insns = vec![
        sbuf(8, 20, 0, 125, 0x04),
        sbuf(8, 21, 0, 4, 0x00),
        sbuf(9, 22, 0, 4, 0x00),
        sbuf(9, 24, 0, 4, 0x08),
        vec![0xBF06_8005], // s_cmp_eq_u32 s5, 0
        vec![0xBF85_0001], // s_cbranch_scc1 +1 (skip s_mov_b32)
        vec![0xBE80_0306], // s_mov_b32 s0, s6
        sbuf(8, 26, 0, 4, 0x00),
        vec![0xBE82_0384], // s_mov_b32 s2, 4
        sbuf(8, 27, 0, 125, 0x00),
        // r8: offset 4 is now OOB (8 > 4) — proves s2 clobber invalidated cached V#
        sbuf(8, 28, 0, 125, 0x04),
    ];
    let prefix_code = program(&insns);
    insns.extend(store_sgprs(20, 9, OUT));
    let full_code = program(&insns);

    for (label, soff, branch_flag, stride, records) in [
        ("in-bounds unstrided, branch not taken", 0x08u32, 0u32, 0u32, 64u32),
        ("in-bounds unstrided, branch taken (V# B)", 0x08, 1, 0, 64),
        ("unaligned soff, partial tail", 0x09, 0, 0, 15),
        ("x1 imm==0 exact OOB boundary", 0x10, 0, 0, 16),
        ("strided buffer", 0x04, 1, 8, 4),
        ("empty buffer", 0x00, 0, 0, 0),
    ] {
        let vsharp = [
            BASE_A as u32,
            ((BASE_A >> 32) as u32 & 0xFFFF) | ((stride & 0x3FFF) << 16),
            records,
            0,
        ];
        let memory = words_at(&[(BASE_A, &data_a), (BASE_B, &data_b)]);
        let end = console(&Program::new(&prefix_code, false).unwrap(), &mut Words(&memory), |w| {
            w.s[0..4].copy_from_slice(&vsharp);
            w.s[4..7].copy_from_slice(&[soff, branch_flag, BASE_B as u32]);
        });
        let expected = end.s[20..29].to_vec();

        for (stage, host_gfx) in [
            (ShaderStage::Compute, HostGfx::Gfx10_3),
            (ShaderStage::Compute, HostGfx::Gfx12),
            (ShaderStage::Pixel, HostGfx::Gfx10_3),
        ] {
            let opts = ShaderOptions {
                stage,
                user_sgpr_count: 8,
                target: Target { gfx: host_gfx, ..Target::default() },
                ..single_wave32()
            };
            let compiled = translate_gfx10_to_spirv(&full_code, &opts).unwrap();
            assert!(compiled.uses_raw_desc);
            if stage == ShaderStage::Compute {
                let mut mem: HashMap<u64, u32> = memory.iter().copied().collect();
                let push = [vsharp[0], vsharp[1], vsharp[2], vsharp[3], soff, branch_flag, BASE_B as u32, 0];
                eval_spirv_lane0_with_push(&compiled.words, &push, &mut mem);
                let got: Vec<u32> = (0..9).map(|k| mem.get(&(OUT + 4 * k as u64)).copied().unwrap_or(0)).collect();
                assert_eq!(got, expected, "{label} ({stage:?} {host_gfx:?})");
            } else {
                // A pixel stage passes the title's V# through too: no window over it.
            }

            checked(&full_code, &ShaderOptions { strip_custom_ext_for_validation: true, ..opts });
        }
    }
}

#[test]
fn gfx12_tsharp_and_ssharp_shuffles_are_compact_and_valid() {
    let bfe = |v: u32, at: u32, n: u32| (v >> at) & ((1u32 << n) - 1);
    let bfi = |base: u32, v: u32, at: u32, n: u32| {
        let m = ((1u32 << n) - 1) << at;
        (base & !m) | ((v << at) & m)
    };
    let code = [0xF08C_0108, 0x0402_0000, S_ENDPGM];
    // The S# is converted where the program makes it of literals, in s[0:3] here.
    let with_s_sharp = |s_sharp: [u32; 4]| {
        let mut words: Vec<u32> = (0..4u8)
            .flat_map(|k| s_mov(k, s_sharp[usize::from(k)]))
            .collect();
        words.extend(code);
        words_to_bytes(&words)
    };
    let opts = ShaderOptions { workgroup_size: [32, 1, 1], target: Target { gfx: HostGfx::Gfx12, ..Target::default() }, ..ShaderOptions::default() };
    translate_gfx10_to_spirv(&words_to_bytes(&code), &opts).unwrap();
    checked(
        &words_to_bytes(&code),
        &ShaderOptions { strip_custom_ext_for_validation: true, ..opts.clone() },
    );

    // The emitted shuffles against the bit fields moved one at a time, each bit alone and all together.
    for bit in 0..32u32 {
        let x = 1u32 << bit;
        for (t1, t3, [s1, s2, s3]) in [(x, 0, [x, 0, 0]), (0, x, [0, x, 0]), (x, !x, [0, 0, x]), (u32::MAX, u32::MAX, [u32::MAX; 3])] {
            let moved = bfe(t1, 25, 5);
            let base = bfi(bfe(t3, 12, 4), bfe(moved, 3, 1), 4, 1);
            let last = bfi(bfe(t3, 16, 4), bfe(moved, 4, 1), 4, 1);
            let want_t = (bfi(t1, base, 25, 5), bfi(bfi(t3, moved, 12, 3), last, 15, 5));

            let perf_mip = bfe(s1, 24, 4);
            let want_s = [
                bfi(bfi(bfi(0, bfe(s1, 0, 12), 0, 13), bfe(s1, 12, 12), 13, 13), bfe(s1, 28, 4), 28, 4),
                bfi(s2 & 0x2FFF_FFFF, perf_mip, 30, 2),
                bfi(bfi(bfi(0, bfe(perf_mip, 2, 2), 0, 2), bfe(s3, 0, 12), 18, 12), bfe(s3, 30, 2), 30, 2),
            ];

            let mut sgprs = [0; 16];
            (sgprs[9], sgprs[11]) = (t1, t3);
            let converted = translate_gfx10_to_spirv(&with_s_sharp([0, s1, s2, s3]), &opts).unwrap();
            let (t, s) = sampled_descriptors(&converted.words, &sgprs);
            assert_eq!((t[1], t[3]), want_t, "T# {t1:#010x} {t3:#010x}");
            assert_eq!(s[1..], want_s, "S# {s1:#010x} {s2:#010x} {s3:#010x}");
        }
    }
}

#[test]
fn table_cbv_lowering_matches_interpreter_on_partial_and_strided_loads() {
    use crate::native::{ResourceType, RootType, UsedResource};
    use super::HashedTableCbvs;

    const TABLE: u64 = 0x4200_0000;
    const DATA: u64 = TABLE + 256;
    const OUT: u64 = TABLE - 1024;
    const TABLE_OFF: u32 = 0x40;

    let samples: [u32; 24] = std::array::from_fn(|i| 0x1100_0000 + (i as u32 + 1) * 11);

    let prefix = |dwords: u8, imm_offset: u32| {
        let op = [1, 2, 4, 8, 16].iter().position(|&n| n == dwords).unwrap() as u32 + 8;
        vec![
            vec![0xbe88_0304, 0xbe89_0380],                                              // s8 = s4, s9 = 0
            vec![0xf408_0304, (125u32 << 25) | (TABLE_OFF & 0x001F_FFFF)],               // s_load_dwordx4 s[12:15], s[8:9], TABLE_OFF
            vec![0xf400_0506 | (op << 18), (125u32 << 25) | (imm_offset & 0x001F_FFFF)], // s_buffer_load_dword* s[20:..], s[12:15], imm_offset
        ]
    };

    let cbv = UsedResource {
        kind: ResourceType::Cbv,
        root: RootType::Table,
        table_offset_dwords: TABLE_OFF / 4,
        lower_bound: 0,
        stride: 0,
        dwords: 4,
        user_data: 4,
        slot: 0,
    };

    struct Case {
        label: &'static str,
        dwords: u8,
        imm_offset: u32,
        w0: u32,
        stride: u32,
        records: u32,
    }
    let mut cases = Vec::new();
    for extent in [16u32, 12, 8, 4, 0, 3, 7, 11, 15] {
        cases.push(Case { label: "x4 offset 0", dwords: 4, imm_offset: 0, w0: DATA as u32, stride: 0, records: extent });
    }
    cases.extend([
        Case { label: "x4 offset 4 extent 12", dwords: 4, imm_offset: 4, w0: DATA as u32, stride: 0, records: 12 },
        Case { label: "x4 offset 7 unaligned extent 15", dwords: 4, imm_offset: 7, w0: DATA as u32 | 3, stride: 0, records: 15 },
        Case { label: "x1 offset 8 extent 12", dwords: 1, imm_offset: 8, w0: DATA as u32, stride: 0, records: 12 },
        Case { label: "x1 offset 8 extent 11", dwords: 1, imm_offset: 8, w0: DATA as u32, stride: 0, records: 11 },
        Case { label: "x2 offset 0 extent 4", dwords: 2, imm_offset: 0, w0: DATA as u32, stride: 0, records: 4 },
        Case { label: "x2 offset 0 extent 8", dwords: 2, imm_offset: 0, w0: DATA as u32, stride: 0, records: 8 },
        Case { label: "x8 offset 4 partial 20", dwords: 8, imm_offset: 4, w0: DATA as u32, stride: 0, records: 20 },
        Case { label: "x16 offset 0 partial 35", dwords: 16, imm_offset: 0, w0: DATA as u32, stride: 0, records: 35 },
        Case { label: "x16 offset 0 full 64", dwords: 16, imm_offset: 0, w0: DATA as u32, stride: 0, records: 64 },
        Case { label: "x4 strided partial 1x12", dwords: 4, imm_offset: 0, w0: DATA as u32, stride: 12, records: 1 },
        Case { label: "x4 strided >4GiB 0x20000001x8", dwords: 4, imm_offset: 8, w0: DATA as u32, stride: 8, records: 0x2000_0001 },
        Case { label: "x16 strided max 0xffffffffx0x3fff", dwords: 16, imm_offset: 0, w0: DATA as u32, stride: 0x3fff, records: 0xffff_ffff },
        Case { label: "x4 null descriptor", dwords: 4, imm_offset: 0, w0: 0, stride: 0, records: 0 },
    ]);

    let push = [0, 0, 0, 0, TABLE as u32, 0, 0, 0];

    for case in &cases {
        let code = program(&[prefix(case.dwords, case.imm_offset), store_sgprs(20, u32::from(case.dwords), OUT)].concat());
        let vsharp = if case.w0 == 0 {
            [0; 4]
        } else {
            [
                case.w0,
                ((DATA >> 32) as u32 & 0xFFFF) | ((case.stride & 0x3FFF) << 16),
                case.records,
                0,
            ]
        };

        let memory = words_at(&[(TABLE + u64::from(TABLE_OFF), &vsharp), (DATA, &samples)]);
        let start = |w: &mut Wave| w.s[4] = TABLE as u32;
        let end = console(&Program::new(&program(&prefix(case.dwords, case.imm_offset)), false).unwrap(), &mut Words(&memory), start);
        let expected = end.s[20..20 + usize::from(case.dwords)].to_vec();

        let configs = [
            ("sw-base", HostGfx::Gfx10_3, true, false, false),
            ("sw-cbv", HostGfx::Gfx10_3, true, true, false),
            ("sw-cbv-rebased", HostGfx::Gfx10_3, true, true, true),
            ("native-base", HostGfx::Gfx12, false, false, false),
            ("native-cbv", HostGfx::Gfx12, false, true, false),
        ];
        for (mode, host_gfx, full_buffers, specialize, rebased) in configs {
            let target = if rebased {
                Target { gfx: host_gfx, descriptors: super::Descriptors::Indexed, addresses: super::Addresses::Rebased, ..Target::default() }
            } else {
                Target { gfx: host_gfx, ..Target::default() }
            };
            let opts = ShaderOptions {
                user_sgpr_count: 8,
                target,
                full_buffers,
                table_cbvs: if specialize { HashedTableCbvs(vec![cbv]) } else { HashedTableCbvs::default() },
                ..single_wave32()
            };
            let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
            if full_buffers {
                assert_spirv_valid(&compiled.as_bytes());
            } else {
                assert!(compiled.uses_raw_desc);
            }
            let fill = (0..u64::from(case.dwords)).map(|k| (OUT + 4 * k, 0xa5a5_a5a5));
            let mut mem: HashMap<u64, u32> = memory.iter().copied().chain(fill).chain([(0, 0xDEAD_BEEF)]).collect();
            let first = DATA + u64::from(case.imm_offset & !3);
            let bytes = 4 * expected.iter().take_while(|&&w| w != 0).count() as u64;
            let end = if rebased { first + bytes } else { 0 };
            let loads = simt::lane_zero(&compiled.words, &push, end, &mut mem).defined();
            if rebased {
                let table = TABLE + u64::from(TABLE_OFF);
                // Out-of-bounds words intentionally redirect to arena offset 0 (`(0, 4)`) and are
                // masked to zero by `OpSelect`; no other out-of-range read may occur.
                assert!(loads.iter().all(|&(at, n)| {
                    (at == 0 && n == 4)
                        || (at >= table && at + n <= table + 16)
                        || (at >= first && at + n <= end)
                }), "{}: {loads:x?}", case.label);
            }
            let got: Vec<u32> = (0..u64::from(case.dwords)).map(|k| mem[&(OUT + 4 * k)]).collect();
            assert_eq!(
                got, expected,
                "{} (records={}) [{mode}]: got {got:#x?}, interpreter {expected:#x?}",
                case.label, case.records
            );
        }
    }
}

#[test]
fn rebased_table_cbv_clamps_to_arena_bounds_without_branches() {
    use crate::native::{ResourceType, RootType, UsedResource};
    use super::HashedTableCbvs;

    // Arrange
    const ARENA_SIZE: u64 = 1 << 37;
    const HIGH: u64 = 0xa_13ff_fcb0;
    const TABLE: u64 = 0x4200_0000;
    const OUT: u64 = 0x4200_0400;
    const TABLE_OFF: u32 = 0x40;
    let mut insns = vec![
        vec![0xbe88_0304, 0xbe89_0380],                                       // s8 = s4, s9 = 0
        vec![0xf408_0304, (125u32 << 25) | (TABLE_OFF & 0x001F_FFFF)],        // s_load_dwordx4 s[12:15], s[8:9], TABLE_OFF
        vec![0xf400_0506 | (10u32 << 18), 125u32 << 25],                      // s_buffer_load_dwordx4 s[20:23], s[12:15], 0
    ];
    insns.extend(store_sgprs(20, 4, OUT));
    let code = program(&insns);
    let cbv = UsedResource {
        kind: ResourceType::Cbv,
        root: RootType::Table,
        table_offset_dwords: TABLE_OFF / 4,
        lower_bound: 0,
        stride: 0,
        dwords: 4,
        user_data: 4,
        slot: 0,
    };
    let opts = ShaderOptions {
        user_sgpr_count: 8,
        target: Target {
            gfx: HostGfx::Gfx10_3,
            addresses: super::Addresses::Rebased,
            descriptors: super::Descriptors::Indexed,
            ..Target::default()
        },
        full_buffers: true,
        table_cbvs: HashedTableCbvs(vec![cbv]),
        ..single_wave32()
    };
    let compiled = checked(&code, &opts);
    let push = [0, 0, 0, 0, TABLE as u32, 0, 0, 0];

    let cases = [
        ("three 16-byte records above 4 GiB in a 128 GiB arena", HIGH, 16, 3, [0x400, 7, 23, 45]),
        ("straddles arena end (2 in-bounds words, 2 past arena)", ARENA_SIZE - 8, 0, 16, [0x1122_3344, 0x5566_7788, 0, 0]),
        ("starts exactly at arena end", ARENA_SIZE, 0, 16, [0; 4]),
        ("high address near 48-bit limit does not wrap", 0x0000_FFFF_FFFF_FFF0, 0, 16, [0; 4]),
    ];

    // Act & Assert
    // Only the 4 trailing `global_store_dword` arena guards emit selection merges.
    // NVIDIA 620.85.02 can fold select(base < size, size - base, 0)
    // to zero for the high, in-range descriptor. The interpreter alone
    // cannot reproduce that driver optimization.
    let mut differences = HashMap::new();
    let mut comparisons = HashMap::new();
    for (op, args) in spirv_ops(&compiled.words) {
        match (op, args) {
            (OP_I_SUB, [_, id, size, base]) => { differences.insert(*id, (*base, *size)); }
            (OP_U_LESS_THAN, [_, id, base, size]) => { comparisons.insert(*id, (*base, *size)); }
            (OP_SELECT, [_, _, cond, yes, _]) if differences.contains_key(yes) => {
                assert_ne!(comparisons.get(cond), differences.get(yes), "mask the narrowed length instead of the arena remainder");
            }
            _ => {}
        }
    }
    for (label, base, stride, records, want) in cases {
        let vsharp = [base as u32, ((base >> 32) as u32 & 0xFFFF) | (stride << 16), records, 0];
        let words = [(0, 0xDEAD_BEEF), (HIGH, 0x400), (HIGH + 4, 7), (HIGH + 8, 23), (HIGH + 12, 45), (ARENA_SIZE - 8, 0x1122_3344), (ARENA_SIZE - 4, 0x5566_7788)];
        let fill = (0..4).map(|k| (OUT + 4 * k, 0xa5a5_a5a5));
        let mut mem: HashMap<u64, u32> = words.into_iter().chain(words_at(&[(TABLE + u64::from(TABLE_OFF), &vsharp)])).chain(fill).collect();
        let loads = simt::lane_zero(&compiled.words, &push, ARENA_SIZE, &mut mem).defined();
        let outside = loads.iter().any(|&(addr, bytes)| addr.checked_add(bytes).is_none_or(|e| e > ARENA_SIZE));
        assert!(!outside, "{label}: read outside arena: {loads:x?}");
        let got = [mem[&OUT], mem[&(OUT + 4)], mem[&(OUT + 8)], mem[&(OUT + 12)]];
        assert_eq!(got, want, "{label}");
    }
}

#[test]
fn title_and_host_tsharp_round_trip() {
    let host_t = [
        0x1234_5678,
        0xCAFE_BABE,
        0x00FF_00FF,
        0x900F_AFAC,
        0x0000_0001,
        0x0020_0000,
        0x0000_0000,
        0x0000_0000,
    ];
    for gfx in [HostGfx::Gfx10_3, HostGfx::Gfx11, HostGfx::Gfx12] {
        let title = gfx.title_tsharp(host_t);
        assert_eq!(gfx.host_tsharp(title), host_t, "T# round-trip failed for {gfx:?}");
    }
}

/// A vertex program's load by index on the card's own instruction stops at the exact bytes of the
/// view the host staged, as the translation's `Bounds::vertex` does: it reads the IA
/// table's extents beside its V#s. Without the switch nothing of it is there.
#[test]
fn native_vertex_loads_stop_at_the_staged_view_extent() {
    let table_bytes = 16 * u64::from(crate::native::VERTEX_TABLE_ENTRIES);
    for (name, load, card_loads) in [
        // buffer_load_format_xyzw v[4:7], v0, s[4:7], 0 idxen: the strided load, and the translated one for a V# it cannot take
        ("buffer_load_format_xyzw", [0xE00C_2000, 0x8001_0400], &[RADV_RAW_DESC_BUFFER_LOAD; 2][..]),
        // buffer_load_dwordx2 v[4:5], v0, s[4:7], 0 idxen
        ("buffer_load_dwordx2", [0xE034_2000, 0x8001_0400], &[RADV_RAW_DESC_BUFFER_LOAD][..]),
    ] {
        let code = words_to_bytes(&[load[0], load[1], S_ENDPGM]);
        for extents in [false, true] {
            let opts = ShaderOptions {
                stage: ShaderStage::Vertex,
                target: Target { gfx: HostGfx::Gfx12, ..Target::default() },
                vertex_buffer_extents: super::HashedVertexExtents(extents),
                ..ShaderOptions::default()
            };
            let shader = translate_gfx10_to_spirv(&code, &opts).unwrap();
            let calls: Vec<u32> = find_ext_inst_word_counts(&shader.words, RADV_RAW_DESC_EXT_NAME).iter().map(|&(op, _)| op).collect();
            assert_eq!(calls, card_loads, "{name}: the card's own load");
            assert_eq!(has_u64_constant(&shader.words, table_bytes), extents, "{name}, extents {extents}: the view's bytes are read");
        }
    }
}

#[test]
fn native_typed_unaligned_offset_lowering() {
    let mubuf = |op: u32, idxen: bool, offen: bool, offset: u16, soff: u32| -> Vec<u32> {
        let w0 = 0xE000_0000
            | (op & 0x7f) << 18
            | (op >> 7) << 25
            | u32::from(idxen) << 13
            | u32::from(offen) << 12
            | u32::from(offset & 0x0fff);
        let w1 = (soff & 0xff) << 24 | 0x0001_0400;
        vec![w0, w1, S_ENDPGM]
    };
    let mtbuf = |op: u32, fmt: u32, idxen: bool, offen: bool, offset: u16, soff: u32| -> Vec<u32> {
        let w0 = (0x3a << 26)
            | ((fmt & 0x7f) << 19)
            | ((op & 7) << 16)
            | u32::from(idxen) << 13
            | u32::from(offen) << 12
            | u32::from(offset & 0x0fff);
        let w1 = (soff & 0xff) << 24 | (((op >> 3) & 1) << 21) | 0x0001_0400;
        vec![w0, w1, S_ENDPGM]
    };
    let inspect = |words: &[u32]| {
        let insts = spirv_insts(words);
        let votes = insts.iter().filter(|(op, _)| *op == OP_GROUP_NON_UNIFORM_ANY).count();
        let atomics = insts.iter().filter(|(op, _)| *op == OP_ATOMIC_I_ADD).count();
        let calls: Vec<u32> = find_ext_inst_word_counts(words, RADV_RAW_DESC_EXT_NAME)
            .into_iter()
            .map(|(op, _)| op)
            .collect();
        let mut constants = HashMap::new();
        let mut formats = Vec::new();
        let mut shifted = BTreeSet::new();
        for (op, args) in &insts {
            match *op {
                OP_CONSTANT if args.len() == 3 => {
                    constants.insert(args[1], args[2]);
                }
                // FORMAT starts at bit 12. GFX10.3/GFX12 compute shifts the selector table's
                // field from bit 7 and masks it before merging the descriptor.
                OP_BITFIELD_INSERT if constants.get(&args[4]) == Some(&12) => formats.push(constants[&args[5]]),
                OP_SHIFT_LEFT_LOGICAL if constants.get(&args[3]) == Some(&5) => {
                    shifted.insert(args[1]);
                }
                OP_BITWISE_AND if shifted.contains(&args[2]) => {
                    if let Some(&mask) = constants.get(&args[3]) && mask.trailing_zeros() == 12 {
                        assert_eq!(mask >> 12, (1 << mask.count_ones()) - 1);
                        formats.push(mask.count_ones());
                    }
                }
                _ => {}
            }
        }
        (calls, votes, atomics, formats)
    };

    for (label, fmt_bits, opts) in [
        ("gfx10_3", 7, ShaderOptions { target: Target { gfx: HostGfx::Gfx10_3, ..Target::default() }, ..ShaderOptions::default() }),
        ("gfx12", 6, ShaderOptions { target: Target { gfx: HostGfx::Gfx12, ..Target::default() }, ..ShaderOptions::default() }),
        ("gfx11", 6, ShaderOptions { target: Target { gfx: HostGfx::Gfx11, gfx11_native_buffers: true, ..Target::default() }, ..ShaderOptions::default() }),
    ] {
        // GFX12 gives an access by index with no vector or scalar offset the card's strided op first.
        let strided = |by_index: bool| usize::from(by_index && label == "gfx12");
        for (case, prog, by_index) in [
            ("mubuf_idxen_aligned", mubuf(3, true, false, 0, 128), true),
            ("mubuf_store_idxen_aligned", mubuf(7, true, false, 0, 128), true),
            ("mtbuf_8_unorm_offen", mtbuf(3, 1, false, true, 0, 128), false),
            ("mtbuf_16x4_aligned_off4", mtbuf(3, 71, true, false, 4, 128), true),
        ] {
            let shader = translate_gfx10_to_spirv(&words_to_bytes(&prog), &opts).unwrap();
            let (calls, votes, _, formats) = inspect(&shader.words);
            assert!(!formats.is_empty() && formats.iter().all(|&w| w == fmt_bits), "{label}/{case}: V# FORMAT widths {formats:?}");
            assert_eq!(calls.len(), 1 + strided(by_index), "{label}/{case}: single translated native op");
            assert_eq!(votes, 0, "{label}/{case}: no unaligned fallback emitted");
        }

        for (case, prog, op_id, by_index) in [
            ("mubuf_load_offen", mubuf(3, false, true, 0, 128), RADV_RAW_DESC_BUFFER_LOAD, false),
            ("mubuf_store_offen", mubuf(7, false, true, 0, 128), RADV_RAW_DESC_BUFFER_STORE, false),
            ("mubuf_d16_load_offen", mubuf(0x83, false, true, 0, 128), RADV_RAW_DESC_BUFFER_LOAD, false),
            ("mubuf_d16_store_x_offen", mubuf(0x84, false, true, 0, 128), RADV_RAW_DESC_BUFFER_STORE, false),
            ("mubuf_load_soff", mubuf(3, true, false, 0, 8), RADV_RAW_DESC_BUFFER_LOAD, false),
            ("mubuf_load_inst_off2", mubuf(3, true, false, 2, 128), RADV_RAW_DESC_BUFFER_LOAD, true),
        ] {
            let shader = translate_gfx10_to_spirv(&words_to_bytes(&prog), &opts).unwrap();
            let (calls, votes, _, formats) = inspect(&shader.words);
            assert!(!formats.is_empty() && formats.iter().all(|&w| w == fmt_bits), "{label}/{case}: V# FORMAT widths {formats:?}");
            assert_eq!(calls, vec![op_id; 3 + strided(by_index)], "{label}/{case}: fast + raw32 + split-channel ops");
            assert!(votes >= 2, "{label}/{case}: wave-uniform unaligned + handled guards");
        }

        for (case, prog, min_loads) in [
            ("mtbuf_16x4_off2", mtbuf(3, 71, true, false, 2, 128), 10), // fast + split + 8x u8 static odd-byte
            ("mtbuf_10_10_10_2_off1", mtbuf(3, 50, true, false, 1, 128), 5), // fast + 4x u8 static decode
            ("mtbuf_32x2_soff", mtbuf(3, 64, true, false, 0, 8), 2), // fast + raw32
            ("mtbuf_8x4_off1", mtbuf(3, 60, true, false, 1, 128), 2), // fast + split-1B only
        ] {
            let shader = translate_gfx10_to_spirv(&words_to_bytes(&prog), &opts).unwrap();
            let (calls, votes, _, formats) = inspect(&shader.words);
            assert!(!formats.is_empty() && formats.iter().all(|&w| w == fmt_bits), "{label}/{case}: V# FORMAT widths {formats:?}");
            assert!(calls.len() >= min_loads && calls.iter().all(|&op| op == RADV_RAW_DESC_BUFFER_LOAD), "{label}/{case}: {calls:?}");
            assert!(votes >= 2, "{label}/{case}: wave-uniform guards");
        }

        // 4. card_check invariant: still exactly 1 atomic record site per access even on offen.
        const RING: u64 = 0x1e_0000_0000;
        let check_opts = ShaderOptions { card_check: Some(RING), ..opts.clone() };
        for prog in [mubuf(3, false, true, 0, 128), mubuf(7, false, true, 0, 128)] {
            let shader = translate_gfx10_to_spirv(&words_to_bytes(&prog), &check_opts).unwrap();
            let (_, _, atomics, _) = inspect(&shader.words);
            assert_eq!(atomics, 1, "{label}: card_check keeps 1 atomic site per access");
        }
    }
}

/// A structured `V#` turned into a raw view (`s_and_b32 w1, 0xc000ffff`,
/// `s_or_b32 w3, 0x30000000`) has stride 0 and `OOB_SELECT` 3 whatever the table held, so
/// `buffer_modes` folds them. The folded software path must read what the interpreter reads,
/// in and out of range.
#[test]
fn known_raw_view_buffer_reads_match_interpreter() {
    const TABLE: u64 = 0x4200_0000;
    const DATA: u64 = TABLE + 256;
    const OUT: u64 = TABLE + 1024;
    const TABLE_OFF: u32 = 0x40;
    let samples: [u32; 16] = std::array::from_fn(|i| 0x2200_0000 + (i as u32 + 1) * 13);

    let s = |op: &str, d: u8, a: Arg, b: Arg| asm(op, Some(Arg::S(d)), &[a, b]);
    // The title's raw-view idiom on the V# in s[12:15], then one dword read at v0 (+ imm offset).
    let prefix = |imm: u32, idxen: bool| -> Vec<Vec<u32>> {
        vec![
            vec![0xbe88_0304, 0xbe89_0380],                                // s8 = s4, s9 = 0
            vec![0xf408_0304, (125u32 << 25) | (TABLE_OFF & 0x001F_FFFF)], // s_load_dwordx4 s[12:15], s[8:9], TABLE_OFF
            s("s_bfe_u32", 10, Arg::S(13), Arg::Lit(0x000e_0010)),
            s("s_max_u32", 10, Arg::S(10), Arg::Code(129)),
            s("s_and_b32", 15, Arg::S(15), Arg::Lit(0xcfff_ffff)),
            s("s_mul_i32", 14, Arg::S(14), Arg::S(10)),
            s("s_or_b32", 15, Arg::S(15), Arg::Lit(0x3000_0000)),
            s("s_and_b32", 13, Arg::S(13), Arg::Lit(0xc000_ffff)),
            // buffer_load_dword v1, v0, s[12:15], 0 offen|idxen offset:imm
            vec![0xE030_0000 | if idxen { 0x2000 } else { 0x1000 } | (imm & 0xFFF), 0x8003_0100],
        ]
    };

    struct Case {
        label: &'static str,
        imm: u32,
        v0: u32,
        idxen: bool,
        vsharp: [u32; 4],
    }
    let hi = (DATA >> 32) as u32 & 0xFFFF;
    let structured = |stride: u32, elems: u32, oob: u32| [DATA as u32, hi | (stride << 16), elems, oob << 28];
    let cases = [
        Case { label: "structured 16 x 2, first dword", imm: 0, v0: 0, idxen: false, vsharp: structured(16, 2, 1) },
        Case { label: "structured 16 x 2, last dword", imm: 0, v0: 28, idxen: false, vsharp: structured(16, 2, 1) },
        Case { label: "structured 16 x 2, one past", imm: 0, v0: 32, idxen: false, vsharp: structured(16, 2, 1) },
        Case { label: "structured 12 x 3, imm offset at the edge", imm: 4, v0: 28, idxen: false, vsharp: structured(12, 3, 0) },
        Case { label: "structured 12 x 3, imm offset past", imm: 8, v0: 28, idxen: false, vsharp: structured(12, 3, 0) },
        Case { label: "raw table V# (stride 0 kept as 1)", imm: 0, v0: 8, idxen: false, vsharp: structured(0, 12, 3) },
        Case { label: "stride 0x3fff, OOB_SELECT 2 in the table", imm: 0, v0: 60, idxen: false, vsharp: structured(0x3fff, 1, 2) },
        Case { label: "no records", imm: 0, v0: 0, idxen: false, vsharp: structured(16, 0, 1) },
        Case { label: "null V#", imm: 0, v0: 0, idxen: false, vsharp: [0; 4] },
        Case { label: "idxen: the index scales by stride 0", imm: 4, v0: 5, idxen: true, vsharp: structured(16, 2, 1) },
    ];

    let push = [0, 0, 0, 0, TABLE as u32, 0, 0, 0];
    for case in &cases {
        let mut insns = prefix(case.imm, case.idxen);
        insns.insert(0, v_mov(0, case.v0));
        let memory = words_at(&[(TABLE + u64::from(TABLE_OFF), &case.vsharp), (DATA, &samples)]);
        let expected = console(&Program::new(&program(&insns), false).unwrap(), &mut Words(&memory), |w| w.s[4] = TABLE as u32).v[1][0];
        insns.extend([address(2, OUT), global_store(2, 1, 0)]);
        let code = program(&insns);

        let cfg = super::cfg::Cfg::build(&code, false, 0).unwrap();
        let known = super::buffer_modes::analyze(&cfg, false);
        assert_eq!(known.len(), 1, "{}: the read's V# fields are known", case.label);
        assert!(
            known.values().all(|k| k.oob_select == Some(3) && k.stride == Some(0)),
            "{}: {known:?}",
            case.label
        );

        let opts = ShaderOptions {
            user_sgpr_count: 8,
            target: Target { gfx: HostGfx::Gfx10_3, ..Target::default() },
            full_buffers: true,
            ..single_wave32()
        };
        let compiled = checked(&code, &opts);
        let mut mem: HashMap<u64, u32> = memory.into_iter().chain([(OUT, 0xa5a5_a5a5)]).collect();
        eval_spirv_lane0_with_push(&compiled.words, &push, &mut mem);
        assert_eq!(mem[&OUT], expected, "{}: got {:#x}, interpreter {expected:#x}", case.label, mem[&OUT]);
    }
}

#[test]
fn dead_loop_vgpr_uses_zero_for_inactive_lanes_on_nvidia() {
    use Arg::{Code, S, V};
    let code = program(&[
        asm("s_mov_b32", Some(S(126)), &[S(4)]),
        asm("v_mov_b32", Some(V(1)), &[Code(128 + 42)]),
        asm("s_and_saveexec_b32", Some(S(8)), &[S(6)]),
        asm("s_mov_b32", Some(S(126)), &[S(8)]),
        asm("ds_write_b32", None, &[V(0), V(1)]),
        asm("s_add_u32", Some(S(5)), &[S(5), Code(129)]),
        asm("s_cmp_lt_u32", None, &[S(5), Code(132)]),
        vec![0xBF85_FFF8], // s_cbranch_scc1 back to v_mov_b32
    ]);
    for nvidia_shapes in [false, true] {
        let opts = ShaderOptions {
            lds_bytes: 128,
            target: Target { nvidia_shapes, ..Target::default() },
            ..single_wave32()
        };
        let compiled = checked(&code, &opts);

        let ops = || spirv_ops(&compiled.words);
        let constant = |id| {
            ops().find(|(op, a)| *op == OP_CONSTANT && a[1] == id).map(|(_, a)| a[2])
        };
        if nvidia_shapes {
            let (_, select) = ops()
                .find(|(op, a)| *op == OP_SELECT && constant(a[3]) == Some(42))
                .unwrap();
            assert_eq!(constant(select[4]), Some(0), "inactive v1 must be zero");
        } else {
            let (_, store) = ops()
                .find(|(op, a)| *op == OP_STORE && constant(a[1]) == Some(42))
                .unwrap();
            let (_, undef) = ops().find(|(op, _)| *op == OP_UNDEF).unwrap();
            assert!(ops().any(|(op, a)| op == OP_STORE && a == [store[0], undef[1]]));
        }
    }
}

#[test]
fn indexed_abi_layout_and_handle_encoding() {
    use super::indexed_abi::*;

    assert_eq!(BINDING_GLOBALS, 0);
    assert_eq!(BINDING_SAMPLERS, 1);
    assert_eq!(sampled_binding(NUM_F32, SDIM_2D), 3);
    assert_eq!(sampled_binding(NUM_COUNT - 1, SDIM_COUNT - 1), BINDING_STORAGE_BASE - 1);
    assert_eq!(storage_binding(UFAM_COUNT - 1, UDIM_COUNT - 1), TOTAL_BINDINGS - 1);
    assert_eq!(total_sampled_image_descriptors(), 786_432);
    assert_eq!(sampled_binding_capacity(NUM_F32, SDIM_2D), MAX_SAMPLED_IMAGES);

    let h = encode_image_handle(SDIM_CUBE_ARRAY, NUM_U32, true, true, 22, 33);
    assert_eq!(h[0] >> 16, IMG_MAGIC_HI);
    assert_eq!(h[0] & 0xF, SDIM_CUBE_ARRAY);
    assert_eq!((h[0] >> 4) & 3, NUM_U32);
    assert_ne!(h[0] & IMG_FLAG_IS_UAV, 0);
    assert_ne!(h[0] & IMG_FLAG_IS_CUBE_ARRAY, 0);
    assert_ne!(h[0] & IMG_FLAG_IS_R32_ATOMIC, 0);
    assert_eq!(h[1], 22 | (33 << 16));

    let s = encode_sampler_handle(7);
    assert_eq!(s, [SAMP_MAGIC, 7, 0, 0]);
    let lod = sampler_lod_words_from_ssharp([0, 0x0000_0F00, 0x0800_0100, 0]);
    assert_eq!(lod[0] & 0xFFF, 0xF00);
    assert_eq!((lod[0] >> 12) & 0xFFF, 0);
    assert_eq!(lod[1], 0x100);
    let s_lod = encode_sampler_handle_lod(9, lod);
    assert_eq!(s_lod, [SAMP_MAGIC, 9, lod[0], lod[1]]);

    // Unnormalized S# (word 0 bit 15) sets bit 31 and zeroes LOD fields.
    let unnorm = sampler_lod_words_from_ssharp([1 << 15, 0x00FF_0010, 0x0800_0020, 0]);
    assert_eq!(unnorm, [0, 1 << 31]);

    assert_eq!(dxgi_numeric_class(28), NUM_F32); // R8G8B8A8_UNORM
    assert_eq!(dxgi_numeric_class(42), NUM_U32); // R32_UINT
    assert_eq!(dxgi_numeric_class(43), NUM_I32); // R32_SINT
    assert_eq!(view_type_to_sdim(1, true), SDIM_2DMS);
    assert_eq!(sdim_to_udim(SDIM_CUBE_ARRAY), UDIM_2D_ARRAY);
    assert_eq!(gfx10_dim_to_sdim(3, true), SDIM_CUBE_ARRAY);
    assert_eq!(gfx10_dim_to_sdim(3, false), SDIM_CUBE);
}

fn indexed_literal_image(ssharp: [u32; 4], mimg: u32) -> super::CompiledShader {
    let options = ShaderOptions {
        stage: ShaderStage::Pixel,
        target: Target {
            descriptors: super::Descriptors::Indexed,
            ..Target::default()
        },
        ..ShaderOptions::default()
    };
    let mut words = Vec::new();
    for (reg, word) in ssharp.into_iter().enumerate() {
        words.extend([0xBE90_03FF + ((reg as u32) << 16), word]);
    }
    words.extend([mimg, 0x0082_0004, S_ENDPGM]);
    let compiled = checked(&words_to_bytes(&words), &options);
    compiled
}

#[test]
fn indexed_samples_remove_width_bits_before_clamping_the_slot() {
    use super::indexed_abi::{NUM_F32, SDIM_1D, SDIM_2D, sampled_binding};

    for (dim, mimg) in [(SDIM_1D, 0xF080_0100), (SDIM_2D, 0xF080_0108)] {
        let compiled = indexed_literal_image([0; 4], mimg);
        let binding = sampled_binding(NUM_F32, dim);
        let ops = || spirv_ops(&compiled.words);
        let (_, array) = ops()
            .find(|(op, a)| *op == OP_DECORATE && a[1..] == [DEC_BINDING, binding])
            .expect("sampled binding");
        let (_, access) = ops()
            .find(|(op, a)| *op == OP_ACCESS_CHAIN && a[2] == array[0])
            .expect("sampled access");
        let definition = |opcode, id| {
            ops().find(|(op, a)| *op == opcode && a[1] == id).map(|(_, a)| a)
        };
        let clamp = definition(OP_EXT_INST, access[3]).expect("clamped slot");
        assert_eq!(clamp[3], GLSL_U_MIN);
        let masked = definition(OP_BITWISE_AND, clamp[4]).expect("width removed before the clamp");
        assert_eq!(definition(OP_CONSTANT, masked[3]).unwrap()[2], 0x3FFF_FFFF);
        let slot = definition(OP_SELECT, masked[2]).unwrap();
        let valid = definition(OP_I_EQUAL, slot[2]).unwrap();
        let tag = definition(OP_BITWISE_AND, valid[2]).unwrap();
        assert_eq!(definition(OP_CONSTANT, tag[3]).unwrap()[2], 0xFFFF_0040);
    }
}

#[test]
fn indexed_stores_and_atomics_use_their_own_slot_only_for_uavs() {
    use super::indexed_abi::{IMG_FLAG_IS_UAV, NUM_U32, SDIM_2D, encode_image_handle};

    let opts = ShaderOptions { target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() }, ..ShaderOptions::default() };
    for (name, inst) in [
        ("image_store", [0xF020_0F08u32, 0x0002_0004]),
        ("image_atomic_add", [0xF048_2108u32, 0x0002_0004]),
    ] {
        let mut handle = encode_image_handle(SDIM_2D, NUM_U32, true, false, 7, 11);
        handle[1] |= 3 << 30;
        handle[2] = 0x007F_C0FF;
        handle[3] = 0x1000;
        let mut words = Vec::new();
        for (i, &val) in handle[..4].iter().enumerate() {
            words.extend([0xBE88_03FF + ((i as u32) << 16), val]);
        }
        words.extend([inst[0], inst[1], S_ENDPGM]);
        let compiled = checked(&words_to_bytes(&words), &opts);
        let ops = || spirv_ops(&compiled.words);
        let definition = |opcode, id| {
            ops().find(|(op, a)| *op == opcode && a[1] == id).map(|(_, a)| a)
        };
        let (_, select) = ops()
            .find(|(op, a)| {
                *op == OP_SELECT
                    && definition(OP_BITWISE_AND, a[3])
                        .and_then(|c| definition(OP_CONSTANT, c[3]))
                        .is_some_and(|k| k[2] == 0x3FFF)
            })
            .unwrap_or_else(|| panic!("{name}: storage/atomic slot select"));
        let slot = definition(OP_BITWISE_AND, select[3]).unwrap();
        let packed = if name == "image_atomic_add" {
            let shift = definition(OP_SHIFT_RIGHT_LOGICAL, slot[2]).unwrap();
            assert_eq!(definition(OP_CONSTANT, shift[3]).unwrap()[2], 16);
            shift[2]
        } else {
            let (_, call) = ops().find(|(op, _)| *op == OP_FUNCTION_CALL).unwrap();
            let param = ops()
                .filter(|(op, _)| *op == OP_FUNCTION_PARAMETER)
                .position(|(_, p)| p[1] == slot[2])
                .unwrap();
            call[3 + param]
        };
        assert_eq!(definition(OP_CONSTANT, packed).unwrap()[2], handle[1], "{name}");
        let is_uav = definition(OP_LOGICAL_AND, select[2])
            .unwrap_or_else(|| panic!("{name}: slot select must be gated on IMG_FLAG_IS_UAV"));
        let uav_nz = definition(OP_I_NOT_EQUAL, is_uav[3])
            .unwrap_or_else(|| panic!("{name}: IMG_FLAG_IS_UAV non-zero test"));
        let uav_and = definition(OP_BITWISE_AND, uav_nz[2])
            .unwrap_or_else(|| panic!("{name}: IMG_FLAG_IS_UAV mask"));
        assert_eq!(
            definition(OP_CONSTANT, uav_and[3]).unwrap()[2],
            IMG_FLAG_IS_UAV,
            "{name}: expected IMG_FLAG_IS_UAV constant"
        );
    }
}

/// The one literal sampler a module asks for: its S# and whether it compares.
fn literal_sampler(compiled: &super::CompiledShader) -> ([u32; 4], bool) {
    assert_eq!(compiled.literal_samplers.len(), 1);
    (compiled.literal_samplers[0].ssharp, compiled.literal_samplers[0].compare)
}

#[test]
fn indexed_unnormalized_literals_sample_at_level_zero() {
    let ssharp = [0x0000_B092, 0x00C0_0000, 0x1850_0000, 0];
    for (mimg, compare) in [(0xF080_0108, false), (0xF0A0_0108, true)] {
        let compiled = indexed_literal_image(ssharp, mimg);
        let insts = spirv_insts(&compiled.words);
        let (opcode, operand) = if compare { (OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD, 5) } else { (OP_IMAGE_SAMPLE_EXPLICIT_LOD, 4) };
        let (_, sample) = insts.iter().find(|(op, _)| *op == opcode).expect("an explicit-LOD sample for the unnormalized literal");
        assert_eq!(sample[operand], IMG_OP_LOD);
        assert!(insts.iter().any(|(op, args)| *op == OP_CONSTANT && args[1..] == [sample[operand + 1], 0]));
        assert!(count_op(&compiled.words, OP_IMAGE_QUERY_SIZE_LOD) > 0);
        assert_eq!(literal_sampler(&compiled), ([ssharp[0] & !(1 << 15), 0, ssharp[2], 0], compare));
        assert_eq!(count_op(&compiled.words, OP_IMAGE_QUERY_LEVELS), 0);
    }
}

#[test]
fn indexed_unnormalized_literals_clear_anisotropy_ratio() {
    // FORCE_UNNORMALIZED (bit 15), MAX_ANISO_RATIO = 2 (4:1, bits 11:9), aniso bilinear filters
    let ssharp = [0x0000_B492, 0x00C0_0000, 0x1FF0_0100, 0];
    let compiled = indexed_literal_image(ssharp, 0xF080_0108);
    assert_eq!(literal_sampler(&compiled).0, [ssharp[0] & !((1 << 15) | (0x7 << 9)), 0, ssharp[2] & !0x3FFF, 0]);
}

#[test]
fn indexed_unnormalized_literals_normalize_offsets_gradients_and_array_coords() {
    let ssharp = [0x0000_8092, 0x00C0_0000, 0x1850_0100, 0];
    let normalized = [ssharp[0] & !(1 << 15), 0, ssharp[2] & !0x3FFF, 0];
    for (mimg, divides, expected_operand) in [
        (0xF088_0108, 6, IMG_OP_GRAD), // sample_d: XY and two XY gradients
        (0xF0C0_0108, 4, IMG_OP_LOD),  // sample_o: XY and dynamic XY offset
        (0xF080_0128, 2, IMG_OP_LOD),  // 2D array: XY, leaving the layer alone
    ] {
        let compiled = indexed_literal_image(ssharp, mimg);
        assert_eq!(literal_sampler(&compiled).0, normalized);
        let (_, sample) = spirv_ops(&compiled.words).find(|(op, _)| *op == OP_IMAGE_SAMPLE_EXPLICIT_LOD).unwrap();
        assert_eq!(sample[4], expected_operand);
        assert_eq!((count_op(&compiled.words, OP_IMAGE_QUERY_SIZE_LOD), count_op(&compiled.words, OP_F_DIV)), (1, divides));
    }
}

#[test]
fn indexed_unnormalized_repeat_uses_one_sampler_for_any_view_level_count() {
    let compiled = indexed_literal_image([1 << 15, 0, 0, 0], 0xF080_0108);
    assert_eq!(literal_sampler(&compiled), ([0; 4], false));
    assert_eq!((count_op(&compiled.words, OP_IMAGE_QUERY_LEVELS), count_op(&compiled.words, OP_F_DIV)), (0, 2));
}

#[test]
fn indexed_unnormalized_array_lod_query_uses_normalized_xy() {
    let compiled = indexed_literal_image([0x8000, 0x00C0_0040, 0x1850_0100, 0], 0xF180_0328);
    assert_eq!(literal_sampler(&compiled), ([0, 0, 0x1850_0000, 0], false));
    let insts = spirv_insts(&compiled.words);
    let query = insts.iter().find(|(op, _)| *op == OP_IMAGE_QUERY_LOD).unwrap();
    let xy = insts.iter().find(|(op, args)| *op == OP_COMPOSITE_CONSTRUCT && args[1] == query.1[3]).unwrap();
    assert_eq!(xy.1.len(), 4);
    for coord in &xy.1[2..] {
        let divide = insts.iter().find(|(op, args)| *op == OP_F_DIV && args[1] == *coord).unwrap();
        assert!(insts.iter().any(|(op, args)| *op == OP_EXT_INST && args[1] == divide.1[3] && args[3] == GLSL_F_MAX));
    }
    assert!(count_op(&compiled.words, OP_IMAGE_QUERY_SIZE_LOD) > 0);
    assert_eq!(count_op(&compiled.words, OP_IMAGE_QUERY_LEVELS), 0);
}

#[test]
fn indexed_unnormalized_cube_samples_use_normalized_faces() {
    let compiled = indexed_literal_image([1 << 15, 0, 0, 0], 0xF080_0118);
    assert_eq!(literal_sampler(&compiled).0, [0; 4]);
    assert_eq!((count_op(&compiled.words, OP_IMAGE_QUERY_SIZE_LOD), count_op(&compiled.words, OP_IMAGE_QUERY_LEVELS)), (2, 0));
}

#[test]
fn indexed_normalized_literal_keeps_implicit_sampling() {
    let ssharp = [0x0000_0092, 0x00C0_0000, 0x1850_0000, 0];
    let compiled = indexed_literal_image(ssharp, 0xF080_0108);
    assert_eq!(literal_sampler(&compiled).0, ssharp);
    assert!(count_op(&compiled.words, OP_IMAGE_SAMPLE_IMPLICIT_LOD) > 0);
    assert!([OP_IMAGE_QUERY_LEVELS, OP_IMAGE_QUERY_SIZE_LOD, OP_F_DIV].iter().all(|&op| count_op(&compiled.words, op) == 0));
}

#[test]
fn indexed_descriptors_sample_uav_atomic_resinfo_cube_and_literal_sampler_validates() {
    let words = [
        0x9290_A884, // s_bfm_b64 s[16:17], 4, 40
        0xBE92_03FF, 0x0050_0000, // s_mov_b32 s18, 0x0050_0000
        0xBE93_0380, // s_mov_b32 s19, 0
        // Removing the overwritten add also removes its decoration before the sampler constant.
        0x060A_0501, 0x7E0A_0280, // v_add_f32 v5, v1, v2 then v_mov_b32 v5, 0
        0xF080_0F08, 0x0082_0004, // image_sample v[0:3], v[4:5], s[8:15], s[16:19] dim:2D
        0xF080_0F18, 0x00A2_0004, // image_sample v[0:3], v[4:6], s[8:15], s[20:23] dim:CUBE
        0xF000_0F08, 0x0002_0804, // image_load v[8:11], v[4:5], s[8:15] dim:2D
        0xF020_0F08, 0x0002_0004, // image_store v[0:3], v[4:5], s[8:15] dim:2D
        0xF048_2108, 0x0002_0004, // image_atomic_add v0, v[4:5], s[8:15] dmask:1 dim:2D glc
        0xF038_0F08, 0x0002_0004, // image_get_resinfo v[0:3], v4, s[8:15] dmask:0xf dim:2D
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);

    for stage in [ShaderStage::Compute, ShaderStage::Pixel] {
        let opts = ShaderOptions {
            stage,
            target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() },
            ..ShaderOptions::default()
        };
        let mut compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        assert!(!compiled.uses_raw_desc);
        assert!(find_ext_inst_word_counts(&compiled.words, RADV_RAW_DESC_EXT_NAME).is_empty());
        assert_eq!(compiled.literal_samplers.len(), 1);
        assert_eq!(
            compiled.literal_samplers[0].ssharp,
            [0, 0x0000_0F00, 0x0050_0000, 0]
        );
        let patch_at = compiled.literal_samplers[0].word_offset;
        assert_eq!(compiled.words[patch_at], 0);
        compiled.words[patch_at] = 42;
        assert!(spirv_insts(&compiled.words).iter().any(|&(op, a)| op == OP_SPEC_CONSTANT && a[2] == 42));
        assert_spirv_valid(&compiled.as_bytes());
    }
}

#[test]
fn indexed_descriptors_image_get_lod_and_gather_lod_validate() {
    let lod_words = [
        0xF180_0308, 0x0082_0004,
        S_ENDPGM,
    ];
    let lod_opts = ShaderOptions {
        stage: ShaderStage::Pixel,
        wave64: false,
        target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() },
        ..ShaderOptions::default()
    };
    let compiled = translate_gfx10_to_spirv(&words_to_bytes(&lod_words), &lod_opts).unwrap();
    assert!(!compiled.uses_raw_desc);
    assert_spirv_valid(&compiled.as_bytes());

    let gather_words = [
        0xBE90_0380, // s_mov_b32 s16, 0
        0xBE91_03FF, 0x0000_0F00, // s_mov_b32 s17, 0x0000_0F00
        0xBE92_03FF, 0x0050_0000, // s_mov_b32 s18, 0x0050_0000
        0xBE93_0380, // s_mov_b32 s19, 0
        0xF110_0108, 0x0082_0004, // image_gather4_l v[0:3], v[4:6], s[8:15], s[16:19] dmask:1 dim:2D
        S_ENDPGM,
    ];
    let gather_opts = ShaderOptions {
        wave64: false,
        target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() },
        ..ShaderOptions::default()
    };
    let compiled = translate_gfx10_to_spirv(&words_to_bytes(&gather_words), &gather_opts).unwrap();
    assert!(!compiled.uses_raw_desc);
    assert_eq!(compiled.literal_samplers.len(), 1);
    assert_spirv_valid(&compiled.as_bytes());
}

#[test]
fn indexed_descriptors_outlined_image_helpers_reuse_functions_and_validate() {
    // Two calls each of image_load, image_store, and image_get_resinfo with the same
    // dimension/uniformity signature must emit one reusable helper OpFunction per op kind.
    let words = [
        0xF000_0F08, 0x0002_0804, // image_load v[8:11], v[4:5], s[8:15] dim:2D
        0xF000_0F08, 0x0002_0804, // image_load v[8:11], v[4:5], s[8:15] dim:2D
        0xF020_0F08, 0x0002_0004, // image_store v[0:3], v[4:5], s[8:15] dim:2D
        0xF020_0F08, 0x0002_0004, // image_store v[0:3], v[4:5], s[8:15] dim:2D
        0xF038_0F08, 0x0002_0004, // image_get_resinfo v[0:3], v4, s[8:15] dim:2D
        0xF038_0F08, 0x0002_0004, // image_get_resinfo v[0:3], v4, s[8:15] dim:2D
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    let opts = ShaderOptions {
        target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() },
        ..single_wave32()
    };
    let compiled = checked(&code, &opts);
    assert!(!compiled.uses_raw_desc);
    let functions: Vec<&[u32]> = spirv_ops(&compiled.words).filter(|&(op, _)| op == OP_FUNCTION).map(|(_, a)| a).collect();
    assert!(functions.iter().all(|a| a[2] == FUNC_CONTROL_NONE), "outlined helper must use FUNC_CONTROL_NONE");
    assert_eq!((functions.len(), count_op(&compiled.words, OP_FUNCTION_CALL)), (4, 6), "3 shared helpers + 1 entry point, 2 calls each");
}

#[test]
fn indexed_descriptors_leave_raw_path_untouched() {
    let words = [
        0xBE90_0380, // s_mov_b32 s16, 0
        0xBE91_03FF, 0x0000_0F00,
        0xBE92_03FF, 0x0050_0000,
        0xBE93_0380,
        0xF080_0F08, 0x0082_0004, // image_sample v[0:3], v[4:5], s[8:15], s[16:19] dim:2D
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);

    let raw_opts = ShaderOptions::default();
    let raw = translate_gfx10_to_spirv(&code, &raw_opts).unwrap();
    assert!(raw.uses_raw_desc);
    assert!(!find_ext_inst_word_counts(&raw.words, RADV_RAW_DESC_EXT_NAME).is_empty());
    assert!(raw.literal_samplers.is_empty());

    let idx_opts = ShaderOptions { target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() }, ..ShaderOptions::default() };
    let idx = translate_gfx10_to_spirv(&code, &idx_opts).unwrap();
    assert!(!idx.uses_raw_desc);
    assert!(find_ext_inst_word_counts(&idx.words, RADV_RAW_DESC_EXT_NAME).is_empty());
    assert_eq!(idx.literal_samplers.len(), 1);
    assert_spirv_valid(&idx.as_bytes());
}

fn rebased_from_arena(defs: &HashMap<u32, (u32, &[u32])>, globals: u32, id: u32, depth: u32) -> bool {
    let Some(&(op, args)) = defs.get(&id) else { return false };
    if op != OP_I_ADD || depth > 4 {
        return false;
    }
    let first = args[2];
    let arena = defs.get(&first).is_some_and(|&(op, a)| {
        op == OP_LOAD
            && defs.get(&a[2]).is_some_and(|&(op, chain)| {
                op == OP_ACCESS_CHAIN
                    && chain[2] == globals
                    && defs.get(&chain[3]).is_some_and(|&(op, c)| op == OP_CONSTANT && c[2] == 0)
            })
    });
    arena || rebased_from_arena(defs, globals, first, depth + 1)
}

#[test]
fn rebased_addresses_reach_every_title_access_through_the_arena() {
    let code = words_to_bytes(&[
        0xF408_0100, 0xFA00_0000, // s_load_dwordx4 s[4:7], s[0:1], 0
        0xF428_0202, 0xFA00_0000, // s_buffer_load_dwordx4 s[8:11], s[4:7], 0
        0xDC38_8000, 0x047D_0000, // global_load_dwordx4 v[4:7], v[0:1], off
        0xDC78_8000, 0x007D_0402, // global_store_dwordx4 v[2:3], v[4:7], off
        0xDC30_0000, 0x087D_0000, // flat_load_dword v8, v[0:1]
        0xDC70_0000, 0x007D_0802, // flat_store_dword v[2:3], v8
        S_ENDPGM,
    ]);
    // Stripped for spirv-val, and as the card gets it, where GFX10.3 would take buffer accesses
    // on the card's own descriptors (`native_buffers`), which carry unrebased title addresses.
    let rebased_pointers = |addresses, stripped: bool| {
        let opts = ShaderOptions {
            target: Target { descriptors: super::Descriptors::Indexed, addresses, ..Target::default() },
            strip_custom_ext_for_validation: stripped,
            ..ShaderOptions::default()
        };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        if stripped {
            assert_spirv_valid(&compiled.as_bytes());
        } else if addresses == super::Addresses::Rebased {
            assert!(!compiled.uses_raw_desc, "rebased takes no access on the card's own descriptors");
            assert!(find_ext_inst_word_counts(&compiled.words, RADV_RAW_DESC_EXT_NAME).is_empty());
        }
        let insts = spirv_insts(&compiled.words);
        let defs: HashMap<u32, (u32, &[u32])> = insts
            .iter()
            .filter(|(op, a)| a.len() >= 2 && matches!(*op, OP_I_ADD | OP_LOAD | OP_ACCESS_CHAIN | OP_CONSTANT))
            .map(|&(op, a)| (a[1], (op, a)))
            .collect();
        let decorated = |dec: u32, value: u32| -> BTreeSet<u32> {
            insts.iter().filter(|(op, a)| *op == OP_DECORATE && a.len() == 3 && a[1] == dec && a[2] == value).map(|(_, a)| a[0]).collect()
        };
        let globals = decorated(DEC_DESCRIPTOR_SET, 0).intersection(&decorated(DEC_BINDING, 0)).next().copied();
        let pointers: Vec<u32> =
            insts.iter().filter(|(op, a)| *op == OP_CONVERT_U_TO_PTR && a.len() >= 3).map(|(_, a)| a[2]).collect();
        let rebased = globals.map_or(0, |g| pointers.iter().filter(|&&at| rebased_from_arena(&defs, g, at, 0)).count());
        (pointers.len(), rebased)
    };
    for stripped in [true, false] {
        let (pointers, rebased) = rebased_pointers(super::Addresses::Rebased, stripped);
        assert!(pointers >= 6, "stripped={stripped}: the six accesses make pointers: {pointers}");
        assert_eq!(rebased, pointers, "stripped={stripped}: every pointer to title memory starts at the arena");
        let (_, rebased) = rebased_pointers(super::Addresses::Identity, stripped);
        assert_eq!(rebased, 0, "stripped={stripped}: natively no pointer is rebased");
    }
}

fn spirv_has_exec_mode(words: &[u32], mode: u32) -> bool {
    spirv_ops(words).any(|(op, a)| op == OP_EXECUTION_MODE && a.get(1) == Some(&mode))
}

#[test]
fn global_and_flat_loads_honor_dlc_independently_of_glc() {
    let opts = ShaderOptions { workgroup_size: [32, 1, 1], ..ShaderOptions::default() };
    for op in [0xDC30_8000, 0xDC30_0000] { // global_load_dword, flat_load_dword
        for flags in [0, 1 << 12, 1 << 16, (1 << 12) | (1 << 16)] {
            let code = words_to_bytes(&[
                op | flags, 0x037D_0001, // v3, v[1:2]
                0xDC70_9000, 0x007D_0301, // global_store_dword v[1:2], v3, off, dlc
                S_ENDPGM,
            ]);
            let shader = translate_gfx10_to_spirv(&code, &opts).unwrap();
            let insts = spirv_insts(&shader.words);
            let volatile = |wanted: u32, mask_at: usize| {
                insts.iter().any(|(op, args)| {
                    *op == wanted && args.get(mask_at).is_some_and(|mask| mask & MEM_ACCESS_VOLATILE != 0)
                })
            };
            assert_eq!(volatile(OP_LOAD, 3), flags != 0, "op={op:x} flags={flags:x}");
            assert!(!volatile(OP_STORE, 2), "a store with DLC alone stays as it was: op={op:x} flags={flags:x}");
            assert_spirv_valid(&shader.as_bytes());
        }
    }
}

#[test]
fn coherent_global_mem_and_lds_validate_across_targets() {
    let words = [
        0xF404_0100, 0xFA00_0000, // s_load_dwordx2 s[4:5], s[0:1], 0
        0x7E02_0204,              // v_mov_b32 v1, s4
        0x7E04_0205,              // v_mov_b32 v2, s5
        0xDC31_8000, 0x037D_0001, // global_load_dword v3, v[1:2], off glc
        0xD834_0000, 0x0000_0300, // ds_write_b32 v0, v3
        0xBF8A_0000,              // s_barrier
        0xD8D8_0000, 0x0400_0000, // ds_read_b32 v4, v0
        0xDC71_8000, 0x007D_0401, // global_store_dword v[1:2], v4, off glc
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    for target in [
        Target::default(),
        Target {
            descriptors: super::Descriptors::Indexed,
            addresses: super::Addresses::Rebased,
            wave64: super::Wave64::Paired,
            ..Target::default()
        },
    ] {
        let opts = ShaderOptions { lds_bytes: 32_768, target, ..ShaderOptions::default() };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        assert_eq!(compiled.lds_dwords, 32_768 / 4, "{target:?}");
        assert_spirv_valid(&compiled.as_bytes());
    }
}

#[test]
fn multi_mode_barycentrics_deduplicates_builtin_and_validates() {
    // Pixel shader reading persp_sample (v[0:1]), persp_center (v[2:3]), persp_centroid (v[4:5]),
    // and ancillary/SampleId (v6) simultaneously.
    let words = [
        0x0400_0500, // v_add_f32 v0, v0, v2
        0x0400_0900, // v_add_f32 v0, v0, v4
        0x3600_0D00, // v_or_b32  v0, v0, v6
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);
    for target in [
        Target::default(),
        Target {
            descriptors: super::Descriptors::Indexed,
            addresses: super::Addresses::Rebased,
            ..Target::default()
        },
    ] {
        let opts = ShaderOptions {
            stage: ShaderStage::Pixel,
            wave64: false,
            ps_input_addr: (1 << 0) | (1 << 1) | (1 << 2) | (1 << 13),
            target,
            ..ShaderOptions::default()
        };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        let builtins = |builtin: u32| {
            spirv_insts(&compiled.words)
                .iter()
                .filter(|(op, a)| *op == OP_DECORATE && a.len() >= 3 && a[1] == DEC_BUILTIN && a[2] == builtin)
                .count()
        };
        assert_eq!(builtins(BUILTIN_BARY_COORD_KHR), 1, "{target:?}");
        assert_eq!(builtins(BUILTIN_BARY_COORD_NO_PERSP_KHR), 0, "{target:?}");
        assert_eq!(builtins(BUILTIN_SAMPLE_ID), 1, "{target:?}");
        assert_spirv_valid(&compiled.as_bytes());
    }
}

#[test]
fn conservative_depth_requires_a_pixel_depth_export() {
    for (export, has_depth) in [(0xF800_0881, true), (0xF800_080f, false)] {
        let code = words_to_bytes(&[export, 0x0302_0100, S_ENDPGM]);
        for mode in 0..4 {
            let opts = ShaderOptions {
                stage: ShaderStage::Pixel,
                db_shader_control: mode << 13,
                ..ShaderOptions::default()
            };
            let shader = translate_gfx10_to_spirv(&code, &opts).unwrap();
            let has = |flag| spirv_has_exec_mode(&shader.words, flag);
            assert_eq!(has(EXEC_MODE_DEPTH_REPLACING), has_depth);
            assert_eq!(has(EXEC_MODE_DEPTH_LESS), has_depth && mode == 1);
            assert_eq!(has(EXEC_MODE_DEPTH_GREATER), has_depth && mode == 2);
            assert_spirv_valid(&shader.as_bytes());
        }
    }
}

/// Where the quad mask is a word every pixel stage reads, it demotes the hidden pixels and leaves the
/// console's depth-before-shader as it is, so an unmasked draw tests depth as the console does.
#[test]
fn pixel_depth_before_shader_emits_early_fragment_tests() {
    let words = [0xF800_080F, 0x0302_0100, S_ENDPGM];
    let code = words_to_bytes(&words);
    for target in [
        Target::default(),
        Target {
            descriptors: super::Descriptors::Indexed,
            addresses: super::Addresses::Rebased,
            ..Target::default()
        },
        Target { quad_mask_word: true, ..Target::default() },
    ] {
        let without = translate_gfx10_to_spirv(
            &code,
            &ShaderOptions {
                stage: ShaderStage::Pixel,
                wave64: false,
                db_shader_control: 0x0010,
                target,
                ..ShaderOptions::default()
            },
        )
        .unwrap();
        assert!(!spirv_has_exec_mode(&without.words, EXEC_MODE_EARLY_FRAGMENT_TESTS));
        assert_spirv_valid(&without.as_bytes());

        let with = translate_gfx10_to_spirv(
            &code,
            &ShaderOptions {
                stage: ShaderStage::Pixel,
                wave64: false,
                db_shader_control: 0x1010, // bit 12 = DEPTH_BEFORE_SHADER
                target,
                ..ShaderOptions::default()
            },
        )
        .unwrap();
        assert!(spirv_has_exec_mode(&with.words, EXEC_MODE_EARLY_FRAGMENT_TESTS));
        assert_spirv_valid(&with.as_bytes());
        for compiled in [&without, &with] {
            let demotes = spirv_insts(&compiled.words).iter().any(|(op, _)| *op == OP_DEMOTE_TO_HELPER_INVOCATION);
            assert_eq!(demotes, target.quad_mask_word, "{target:?}");
        }
    }
}

#[test]
fn u14_stencil_export_fact_controls_frag_stencil_ref_ext() {
    use super::ops::*;
    // Pixel shader: exp mrtz v0, v1, off, off done (en=0b0011 -> depth in v0, stencil in v1).
    let exp_mrtz_w0 = (0x3Eu32 << 26) | (1u32 << 11) | (8u32 << 4) | 0b0011;
    let exp_mrtz_w1 = 1u32 << 8;
    let code = words_to_bytes(&[exp_mrtz_w0, exp_mrtz_w1, S_ENDPGM]);

    let has_cap = |words: &[u32], cap: u32| {
        spirv_ops(words).any(|(op, ops)| op == OP_CAPABILITY && ops == [cap])
    };
    let has_builtin = |words: &[u32], bi: u32| {
        spirv_ops(words)
            .any(|(op, ops)| op == OP_DECORATE && ops.len() >= 3 && ops[1] == DEC_BUILTIN && ops[2] == bi)
    };

    let default_opts = ShaderOptions {
        stage: ShaderStage::Pixel,
        wave64: false,
        strip_custom_ext_for_validation: true,
        ..ShaderOptions::default()
    };
    let on = translate_gfx10_to_spirv(&code, &default_opts).unwrap();
    assert!(has_cap(&on.words, CAP_STENCIL_EXPORT_EXT));
    assert!(has_builtin(&on.words, BUILTIN_FRAG_STENCIL_REF_EXT));
    assert_spirv_valid(&on.as_bytes());

    let off_opts = ShaderOptions {
        target: Target { stencil_export: false, ..Target::default() },
        ..default_opts
    };
    let off = translate_gfx10_to_spirv(&code, &off_opts).unwrap();
    assert!(!has_cap(&off.words, CAP_STENCIL_EXPORT_EXT));
    assert!(!has_builtin(&off.words, BUILTIN_FRAG_STENCIL_REF_EXT));
    assert_spirv_valid(&off.as_bytes());
}

#[test]
fn u14_lds_limits_fact_caps_workgroup_shared_memory_per_stage() {
    use super::LdsLimits;
    use super::ops::*;

    let code = words_to_bytes(&[0xD8D8_0000, 0x0000_0001, S_ENDPGM]);

    let max_workgroup_array_len = |words: &[u32]| -> u32 {
        let mut const_u32 = HashMap::new();
        let mut arr_len = HashMap::new();
        let mut ptr_elem = HashMap::new();
        let mut best = 0u32;
        for (op, ops) in spirv_ops(words) {
            match op {
                OP_CONSTANT if ops.len() >= 3 => {
                    const_u32.insert(ops[1], ops[2]);
                }
                OP_TYPE_ARRAY if ops.len() >= 3 => {
                    if let Some(&n) = const_u32.get(&ops[2]) {
                        arr_len.insert(ops[0], n);
                    }
                }
                OP_TYPE_POINTER if ops.len() >= 3 && ops[1] == SC_WORKGROUP => {
                    ptr_elem.insert(ops[0], ops[2]);
                }
                OP_VARIABLE if ops.len() >= 3 && ops[2] == SC_WORKGROUP => {
                    if let Some(&ty) = ptr_elem.get(&ops[0])
                        && let Some(&n) = arr_len.get(&ty)
                    {
                        best = best.max(n);
                    }
                }
                _ => {}
            }
        }
        best
    };

    let wave32 = ShaderOptions { lds_bytes: 65_536, strip_custom_ext_for_validation: true, ..single_wave32() };
    let limits = |lds_limits| Target { lds_limits, ..Target::default() };
    for (opts, dwords) in [
        (wave32.clone(), 65_536 / 4),
        (ShaderOptions { target: limits(LdsLimits { compute: 49_152, ..LdsLimits::DEFAULT }), ..wave32.clone() }, 49_152 / 4),
        (ShaderOptions { stage: ShaderStage::Mesh, lds_bytes: 28_672, target: limits(LdsLimits { mesh: 16_384, ..LdsLimits::DEFAULT }), ..wave32.clone() }, 16_384 / 4),
    ] {
        assert_eq!(max_workgroup_array_len(&checked(&code, &opts).words), dwords);
    }
    let task = ShaderOptions { stage: ShaderStage::Amplification, payload_bytes: 256, target: limits(LdsLimits { task: 32_768, ..LdsLimits::DEFAULT }), ..wave32 };
    assert!(max_workgroup_array_len(&checked(&code, &task).words) < 32_768 / 4);
}

#[test]
fn u14_uniform_mesh_outputs_fact_emits_entry_alloc_and_cull_loop() {
    use super::ops::*;
    let code = words_to_bytes(&[
        0xBF00_8000, // s_cmp_eq_u32 s0, 0
        0xBF85_0001, // s_cbranch_scc1 +1
        0xBF90_0009, // s_sendmsg 9 (GS_ALLOC_REQ)
        S_ENDPGM,
    ]);
    let base_opts = ShaderOptions {
        stage: ShaderStage::Mesh,
        mesh_max_vertices: 64,
        mesh_max_primitives: 32,
        strip_custom_ext_for_validation: true,
        ..single_wave32()
    };

    let lazy = translate_gfx10_to_spirv(&code, &base_opts).unwrap();
    assert_eq!(count_op(&lazy.words, OP_SET_MESH_OUTPUTS_EXT), 1);
    assert_eq!(count_op(&lazy.words, OP_LOOP_MERGE), 0);

    let uniform = translate_gfx10_to_spirv(
        &code,
        &ShaderOptions {
            target: Target { uniform_mesh_outputs: true, ..Target::default() },
            ..base_opts.clone()
        },
    )
    .unwrap();
    // Emitted once uniformly at entry (not duplicated at s_sendmsg), with default-cull loop + barrier.
    assert_eq!(count_op(&uniform.words, OP_SET_MESH_OUTPUTS_EXT), 1);
    assert_eq!(count_op(&uniform.words, OP_LOOP_MERGE), 1);
    assert!(count_op(&uniform.words, OP_CONTROL_BARRIER) >= 1);
    assert_spirv_valid(&uniform.as_bytes());

    // Two-path non-NGG Mesh shader with early-out `s_sendmsg 9; s_endpgm` and fallthrough
    // `s_sendmsg 9; s_endpgm`: default target (`uniform_mesh_outputs: false`) must still emit
    // both `OpSetMeshOutputsEXT` sites, while `uniform_mesh_outputs: true` emits only the entry one.
    let two_path = words_to_bytes(&[
        0xBF00_8000, // s_cmp_eq_u32 s0, 0
        0xBF85_0002, // s_cbranch_scc1 +2
        0xBF90_0009, // s_sendmsg 9 (GS_ALLOC_REQ)
        S_ENDPGM,
        0xBF90_0009, // s_sendmsg 9 (GS_ALLOC_REQ)
        S_ENDPGM,
    ]);
    let two_default = translate_gfx10_to_spirv(&two_path, &base_opts).unwrap();
    assert_eq!(count_op(&two_default.words, OP_SET_MESH_OUTPUTS_EXT), 2);
    assert_spirv_valid(&two_default.as_bytes());

    let two_uniform = translate_gfx10_to_spirv(
        &two_path,
        &ShaderOptions {
            target: Target { uniform_mesh_outputs: true, ..Target::default() },
            ..base_opts
        },
    )
    .unwrap();
    assert_eq!(count_op(&two_uniform.words, OP_SET_MESH_OUTPUTS_EXT), 1);
    assert_spirv_valid(&two_uniform.as_bytes());
}

#[test]
fn u14_guarded_lane_shuffle_fact_guards_readlane_with_ballot() {
    use crate::harness::asm::{Arg, program};
    use super::ops::*;

    let code = program(&[
        asm("v_readlane_b32", Some(Arg::S(0)), &[Arg::V(0), Arg::S(1)]),
    ]);

    for wave64 in [false, true] {
        let base_opts = ShaderOptions {
            wave64,
            workgroup_size: [if wave64 { 64 } else { 32 }, 1, 1],
            strip_custom_ext_for_validation: true,
            ..ShaderOptions::default()
        };
        let direct = translate_gfx10_to_spirv(&code, &base_opts).unwrap();
        assert_eq!(count_op(&direct.words, OP_GROUP_NON_UNIFORM_SHUFFLE), 1);
        assert_spirv_valid(&direct.as_bytes());

        let guarded = translate_gfx10_to_spirv(
            &code,
            &ShaderOptions {
                target: Target { guarded_lane_shuffle: true, ..Target::default() },
                ..base_opts
            },
        )
        .unwrap();
        assert_eq!(count_op(&guarded.words, OP_GROUP_NON_UNIFORM_SHUFFLE), 1);
        assert_eq!(
            count_op(&guarded.words, OP_GROUP_NON_UNIFORM_BALLOT),
            count_op(&direct.words, OP_GROUP_NON_UNIFORM_BALLOT) + 1
        );
        assert_spirv_valid(&guarded.as_bytes());
    }
}

#[test]
fn u14_widen_rcp_f16_fact_selects_f16_or_f32_division() {
    use crate::harness::asm::{Arg, program};
    use super::ops::*;

    let code = program(&[
        asm("v_rcp_f16", Some(Arg::V(0)), &[Arg::V(1)]),
    ]);
    let base_opts = ShaderOptions { strip_custom_ext_for_validation: true, ..single_wave32() };

    let fdiv_widths = |words: &[u32]| -> Vec<u32> {
        let mut float_width = HashMap::new();
        let mut out = Vec::new();
        for (op, ops) in spirv_ops(words) {
            if op == OP_TYPE_FLOAT && ops.len() >= 2 {
                float_width.insert(ops[0], ops[1]);
            } else if op == OP_F_DIV
                && !ops.is_empty()
                && let Some(&w) = float_width.get(&ops[0])
            {
                out.push(w);
            }
        }
        out
    };

    let native = translate_gfx10_to_spirv(&code, &base_opts).unwrap();
    assert_eq!(fdiv_widths(&native.words), vec![16]);
    assert_spirv_valid(&native.as_bytes());

    let widened = translate_gfx10_to_spirv(
        &code,
        &ShaderOptions {
            target: Target { widen_rcp_f16: true, ..Target::default() },
            ..base_opts
        },
    )
    .unwrap();
    assert_eq!(fdiv_widths(&widened.words), vec![32]);
    assert_spirv_valid(&widened.as_bytes());
}

#[test]
fn nvidia_shapes_reload_after_a_relative_vgpr_write_and_hoist_the_position_export() {
    use crate::harness::asm::{Arg, program};
    use super::ops::*;

    // Relative VGPR write (`v_movreld_b32`) inside a conditional branch must invalidate the
    // dominator cache at the merge so subsequent reads reload from the VGPR array rather than
    // reusing the pre-branch constant `1.0` (`0x3f800000`).
    let mut rel_words = Vec::new();
    rel_words.extend(v_mov(1, 0x3F80_0000));
    rel_words.push(0xBF00_8000); // s_cmp_eq_u32 s0, 0
    rel_words.push(0xBF85_0002); // s_cbranch_scc1 +2
    rel_words.push(0xBEFC_0380); // s_mov_b32 m0, 0
    rel_words.push(0x7E02_8502); // v_movreld_b32 v1, v2
    rel_words.extend(asm("v_add_f32", Some(Arg::V(3)), &[Arg::V(1), Arg::V(1)]));
    rel_words.push(S_ENDPGM);
    let rel_code = words_to_bytes(&rel_words);
    {
        let rel_spv = checked(
            &rel_code,
            &ShaderOptions {
                target: Target { nvidia_shapes: true, ..Target::default() },
                strip_custom_ext_for_validation: true,
                ..single_wave32()
            },
        );
        let mut def_op: HashMap<u32, (u32, Vec<u32>)> = HashMap::new();
        let mut fadd_operands = None;
        for (opcode, ops) in spirv_ops(&rel_spv.words) {
            if matches!(opcode, OP_LOAD | OP_BITCAST | OP_CONSTANT) && ops.len() >= 2 {
                def_op.insert(ops[1], (opcode, ops.to_vec()));
            }
            if opcode == OP_F_ADD && ops.len() >= 4 {
                fadd_operands = Some((ops[2], ops[3]));
            }
        }
        let (lhs, rhs) = fadd_operands.expect("expected OpFAdd for v_add_f32 v3, v1, v1");
        for operand in [lhs, rhs] {
            let (opc, ops) = def_op.get(&operand).expect("operand should be defined");
            let src_op = if *opc == OP_BITCAST {
                def_op.get(&ops[2]).map(|(o, _)| *o)
            } else {
                Some(*opc)
            };
            assert_eq!(
                src_op,
                Some(OP_LOAD),
                "post-merge v1 read must reload from VGPR storage after v_movreld_b32, not reuse constant"
            );
        }
    }

    let vs_code = program(&[
        v_mov(0, 0x3F80_0000),
        v_mov(1, 0x3F80_0000),
        v_mov(2, 0x3F80_0000),
        v_mov(3, 0x3F80_0000),
        asm("v_add_f32", Some(Arg::V(4)), &[Arg::V(0), Arg::V(1)]),
        vec![(0x3Eu32 << 26) | (12u32 << 4) | 0xF, (3 << 24) | (2 << 16) | (1 << 8)], // exp pos0 v0..v3
        vec![(0x3Eu32 << 26) | (1u32 << 11) | (32u32 << 4) | 0xF, (4 << 24) | (4 << 16) | (4 << 8) | 4], // exp param0 v4 done
    ]);
    let pos_store_before_fadd = |spv: &[u32]| -> bool {
        let pos_var = spirv_ops(spv)
            .find_map(|(op, ops)| {
                (op == OP_DECORATE && ops.len() >= 3 && ops[1] == DEC_BUILTIN && ops[2] == BUILTIN_POSITION)
                    .then_some(ops[0])
            })
            .expect("Position output var");
        let mut pos_store_idx = None;
        let mut fadd_idx = None;
        for (idx, (op, ops)) in spirv_ops(spv).enumerate() {
            if op == OP_STORE && !ops.is_empty() && ops[0] == pos_var {
                pos_store_idx.get_or_insert(idx);
            }
            if op == OP_F_ADD {
                fadd_idx.get_or_insert(idx);
            }
        }
        pos_store_idx.expect("Position OpStore") < fadd_idx.expect("OpFAdd")
    };
    let vs_unshaped = translate_gfx10_to_spirv(
        &vs_code,
        &ShaderOptions {
            stage: ShaderStage::Vertex,
            wave64: false,
            strip_custom_ext_for_validation: true,
            ..ShaderOptions::default()
        },
    )
    .unwrap();
    assert!(!pos_store_before_fadd(&vs_unshaped.words));
    assert_spirv_valid(&vs_unshaped.as_bytes());

    // NVIDIA's shapes hoist the position export.
    let vs_shaped = translate_gfx10_to_spirv(
        &vs_code,
        &ShaderOptions {
            stage: ShaderStage::Vertex,
            wave64: false,
            target: Target { nvidia_shapes: true, ..Target::default() },
            strip_custom_ext_for_validation: true,
            ..ShaderOptions::default()
        },
    )
    .unwrap();
    assert!(pos_store_before_fadd(&vs_shaped.words));
    assert_spirv_valid(&vs_shaped.as_bytes());
}

/// A native `s_buffer_load_dword*` with a register `soff` reads what `gfx10::exec` reads at the
/// ends of the offset space: either side of 2 GiB, at the top of 32 bits (no sum wraps into the
/// buffer), and past 4 GiB in a strided V# whose limit is that large. That the console does the
/// same there is not proven.
#[test]
fn dynamic_soff_s_buffer_load_matches_gfx10_exec_at_the_offset_space_ends() {
    const BASE: u64 = 0x5_0000_0000;
    const OUT: u64 = 0x2_0000_0000;

    struct Marks(HashMap<u64, u32>);
    impl Host for Marks {
        fn read(&mut self, addr: u64, out: &mut [u8]) -> bool {
            let Some(off) = addr.checked_sub(BASE) else { return false };
            let mark = 0xC000_0001u32.wrapping_add((off / 4) as u32);
            self.0.insert(addr, mark);
            out.copy_from_slice(&mark.to_le_bytes());
            true
        }
    }

    // (opcode, dwords, immediate); s4 is the register offset, s[0:3] the V#.
    let rebased = Target { descriptors: super::Descriptors::Indexed, addresses: super::Addresses::Rebased, ..Target::default() };
    for (target, op, dwords, imm) in [Target::default(), rebased].into_iter().flat_map(|t| {
        [(8u32, 1u32, 0x20u32), (9, 2, 0), (10, 4, 0x10), (11, 8, 0), (12, 16, 0x40), (12, 16, 0x00FF_FFC0)].map(|(op, dwords, imm)| (t, op, dwords, imm))
    }) {
        let mut insns = vec![vec![0xF400_0000 | (op << 18) | (20 << 6), (4 << 25) | imm]];
        let prefix = program(&insns);
        insns.extend(store_sgprs(20, dwords, OUT));
        let full = program(&insns);
        let opts = ShaderOptions { user_sgpr_count: 8, target, ..single_wave32() };
        let compiled = translate_gfx10_to_spirv(&full, &opts).unwrap();
        checked(&full, &ShaderOptions { strip_custom_ext_for_validation: true, ..opts });
        let prog = Program::new(&prefix, false).unwrap();

        for (stride, records) in [
            (0u32, 64u32),
            (0, 0x8000_0008),
            (0, 0xFFFF_FFF0),
            (0, u32::MAX),
            (16, 0x1000_0000), // 4 GiB exactly
            (16, 0x1000_0002), // 4 GiB + 32
            (16, 0x4000_0000), // 16 GiB
        ] {
            for soff in [0u32, 0x24, 0x31, 0x7FFF_FFF0, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0004, 0xFEFF_FFF0, 0xFFFF_FFC0, 0xFFFF_FFF0, 0xFFFF_FFFC, u32::MAX] {
                let vsharp = [BASE as u32, (BASE >> 32) as u32 | stride << 16, records, 0];
                let mut host = Marks(HashMap::new());
                let end = console(&prog, &mut host, |w| {
                    w.s[0..4].copy_from_slice(&vsharp);
                    w.s[4] = soff;
                });
                let expected = end.s[20..20 + dwords as usize].to_vec();
                let mut mem = host.0;
                let space = if target.addresses == super::Addresses::Rebased { 1 << 37 } else { 0 };
                let push = [vsharp[0], vsharp[1], vsharp[2], vsharp[3], soff, 0, 0, 0];
                let loads = simt::lane_zero(&compiled.words, &push, space, &mut mem).defined();
                if space != 0 {
                    assert!(loads.iter().all(|&(addr, _)| addr >= BASE), "unexpected scalar read: {loads:x?}");
                }
                let got: Vec<u32> = (0..u64::from(dwords)).map(|k| mem[&(OUT + 4 * k)]).collect();
                assert_eq!(got, expected, "{:?} x{dwords} imm {imm:#x}, stride {stride}, records {records:#x}, soff {soff:#x}", target.addresses);
            }
        }
    }
}

/// A title access past the arena's end reads the arena's first bytes, as one that starts past it
/// does: the last offset an access may start at depends on its size.
#[test]
fn a_global_load_past_the_arena_end_by_its_own_size_reads_the_arenas_first_bytes() {
    const OUT: u64 = 0x2_0000_0000;
    const SIZE: u64 = 0x5_0000_0000;
    let target = Target { descriptors: super::Descriptors::Indexed, addresses: super::Addresses::Rebased, ..Target::default() };
    // (load, its first word, address, expected): global_load_dword and _ushort v4, v[2:3], off
    let dword = 0xdc30_8000u32;
    let ushort = 0xdc28_8000u32;
    for (form, op, at, want) in [
        ("dword at the last dword", dword, SIZE - 4, 0xb3b2_b1b0u32),
        ("dword two bytes short of the end", dword, SIZE - 2, 0xa3a2_a1a0),
        ("ushort at the last two bytes", ushort, SIZE - 2, 0xb3b2),
        ("ushort at the last byte", ushort, SIZE - 1, 0xa1a0),
    ] {
        let insns = vec![
            address(2, at),
            vec![op, 0x047d_0002],
            address(6, OUT),
            vec![0xdc70_8000, 0x007d_0406],
        ];
        let opts = ShaderOptions { target, ..single_wave32() };
        let compiled = translate_gfx10_to_spirv(&program(&insns), &opts).unwrap();
        let mut mem: HashMap<u64, u32> = [(0, 0xa3a2_a1a0), (SIZE - 4, 0xb3b2_b1b0), (OUT, 0)].into_iter().collect();
        simt::lane_zero(&compiled.words, &[0; 8], SIZE, &mut mem).defined();
        assert_eq!(mem[&OUT], want, "{form}");
    }
}

#[test]
fn s_buffer_load_of_the_programs_own_code_keeps_only_the_dwords_in_the_buffer() {
    const OUT: u64 = 0x2_0000_0000;
    const TABLE: [u32; 4] = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];

    // The buffer is the table after s_endpgm, whole or cut short; the load reads all four dwords.
    for records in [16u32, 12, 8, 4] {
        let mut insns = vec![
            vec![0xBE80_1F00],             // s_getpc_b64 s[0:1]
            vec![0x8000_FF00, 0],          // s_add_u32 s0, s0, table - 4
            vec![0x8201_8001],             // s_addc_u32 s1, s1, 0
            vec![0xBE82_03FF, records],    // s_mov_b32 s2, records
            vec![0xBE83_0380],             // s_mov_b32 s3, 0
            vec![0xF400_0000 | (10 << 18) | (20 << 6), 125 << 25], // s_buffer_load_dwordx4 s[20:23], s[0:3], 0
        ];
        insns.extend(store_sgprs(20, 4, OUT));
        let mut code = program(&insns);
        insns[1][1] = code.len() as u32 - 4;
        code = program(&insns);
        code.extend(TABLE.iter().flat_map(|w| w.to_le_bytes()));
        let opts = ShaderOptions { user_sgpr_count: 8, ..single_wave32() };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        let expected = console(&Program::new(&code, false).unwrap(), &mut Words(&[]), |_| {}).s[20..24].to_vec();
        assert_eq!(&expected[..records as usize / 4], &TABLE[..records as usize / 4], "the interpreter reads the table");
        let mut mem = HashMap::new();
        eval_spirv_lane0_with_push(&compiled.words, &[0; 8], &mut mem);
        let got: Vec<u32> = (0..4).map(|k| mem[&(OUT + 4 * k)]).collect();
        assert_eq!(got, expected, "{records} bytes in the buffer");
    }
}

#[test]
fn paired_compute_flattens_local_size_and_rebuilds_invocation_id() {
    const OUT: u64 = 0x0400_0000;
    let mut words = Vec::new();
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(4)), &[Arg::Code(128 + 8), Arg::V(1)]));
    words.extend(asm("v_or_b32", Some(Arg::V(3)), &[Arg::V(0), Arg::V(4)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(5)), &[Arg::Code(128 + 16), Arg::V(2)]));
    words.extend(asm("v_or_b32", Some(Arg::V(3)), &[Arg::V(3), Arg::V(5)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(6)), &[Arg::Code(128 + 3), Arg::V(1)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(6)), &[Arg::V(0), Arg::V(6)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(7)), &[Arg::Code(128 + 6), Arg::V(2)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(6)), &[Arg::V(6), Arg::V(7)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(6)), &[Arg::Code(128 + 2), Arg::V(6)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(8)), &[Arg::Lit(OUT as u32), Arg::V(6)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(9)), &[Arg::Code(128)]));
    // global_store_dword v[8:9], v3, off (FLAT seg=2, op=0x1c, saddr=0x7d, data=v3, addr=v8)
    words.extend([0xDC70_8000, 0x007D_0308]);
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);

    let local_size_of = |spv: &[u32]| -> [u32; 3] {
        spirv_ops(spv)
            .find_map(|(op, a)| {
                (op == super::ops::OP_EXECUTION_MODE && a.len() >= 5 && a[1] == super::ops::EXEC_MODE_LOCAL_SIZE)
                    .then(|| [a[2], a[3], a[4]])
            })
            .expect("expected OpExecutionMode LocalSize")
    };
    let uses_local_id_builtin = |spv: &[u32]| -> bool {
        spirv_ops(spv).any(|(op, a)| {
            op == super::ops::OP_DECORATE
                && a.len() >= 3
                && a[1] == super::ops::DEC_BUILTIN
                && a[2] == super::ops::BUILTIN_LOCAL_INVOCATION_ID
        })
    };

    // Wave64::Paired flattens multi-dimensional compute groups to [N, 1, 1] with N % 32 == 0
    // (satisfying VUID-VkPipelineShaderStageCreateInfo-pNext-02757) and rebuilds LocalInvocationId
    // from LocalInvocationIndex. An aligned group and a native one keep the builtin.
    use super::Wave64::{Native, Paired};
    let on = |wave64: bool, workgroup_size: [u32; 3], mode| {
        ShaderOptions { wave64, workgroup_size, target: Target { wave64: mode, ..Target::default() }, strip_custom_ext_for_validation: true, ..ShaderOptions::default() }
    };
    for (opts, local_size, builtin) in [
        (on(true, [8, 8, 1], Paired), [64, 1, 1], false),
        (on(false, [8, 8, 1], Paired), [64, 1, 1], false),
        (on(true, [16, 16, 1], Paired), [256, 1, 1], false),
        (on(false, [4, 4, 2], Paired), [32, 1, 1], false),
        (on(true, [16, 1, 1], Paired), [64, 1, 1], false),
        (on(true, [64, 1, 1], Paired), [64, 1, 1], true),
        (on(true, [8, 8, 1], Native), [8, 8, 1], true),
    ] {
        let compiled = checked(&code, &opts);
        let wg = opts.workgroup_size;
        assert_eq!(local_size_of(&compiled.words), local_size, "wg={wg:?} wave64={}", opts.wave64);
        assert_eq!(uses_local_id_builtin(&compiled.words), builtin, "wg={wg:?}: the id from the index or the builtin");
        if !builtin {
            assert_eq!(compiled.workgroup_size, local_size, "wg={wg:?}");
        }
    }

    for [gx, gy, gz] in [[8u32, 8, 1], [4, 4, 2]] {
        let total = gx * gy * gz;
        let opts = ShaderOptions {
            wave64: false,
            workgroup_size: [gx, gy, gz],
            target: Target {
                wave64: super::Wave64::Paired,
                ..Target::default()
            },
            strip_custom_ext_for_validation: true,
            ..ShaderOptions::default()
        };
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap();
        let mut mem = HashMap::new();
        simt::run_workgroup(&compiled.words, total as usize, &mut mem);
        for idx in 0..total {
            let x = idx % gx;
            let y = (idx / gx) % gy;
            let z = idx / (gx * gy);
            let slot = x + (y << 3) + (z << 6);
            let expected = x | (y << 8) | (z << 16);
            assert_eq!(
                mem.get(&(OUT + 4 * u64::from(slot))),
                Some(&expected),
                "group [{gx},{gy},{gz}] idx={idx} expected ({x},{y},{z})"
            );
        }
    }
}

#[test]
fn a_valu_write_into_scalar_code_254_leaves_exec() {
    const OUT: u64 = 0x0400_0000;
    let cases = [
        // VOP3 v_readlane_b32 with vdst 254, reading lane 0 of v1 = 0
        ("v_readlane_b32", [0xD400_0000 | 0x360 << 16 | 254, (256 + 1) | (128 << 9)]),
        // VOP3 v_cmp_ne_u32 with vdst 254, comparing v0 with itself: no lane is set
        ("v_cmp_ne_u32", [0xD400_0000 | 0x0c5 << 16 | 254, 256 | (256 << 9)]),
    ];
    for (what, write) in cases {
        let mut words = Vec::new();
        words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::Code(128)]));
        words.extend(write);
        words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(126)]));
        words.extend(asm("v_lshlrev_b32", Some(Arg::V(2)), &[Arg::Code(128 + 2), Arg::V(0)]));
        words.extend(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::Lit(OUT as u32), Arg::V(2)]));
        words.extend(asm("v_mov_b32", Some(Arg::V(3)), &[Arg::Code(128)]));
        // global_store_dword v[2:3], v4, off
        words.extend([0xDC70_8000, 0x007D_0402]);
        words.push(S_ENDPGM);
        let opts = ShaderOptions {
            workgroup_size: [32, 1, 1],
            target: Target { wave64: super::Wave64::Native, ..Target::default() },
            ..ShaderOptions::default()
        };
        let compiled = translate_gfx10_to_spirv(&words_to_bytes(&words), &opts).unwrap();
        let mut mem = HashMap::new();
        simt::run_workgroup(&compiled.words, 32, &mut mem);
        let stored: Vec<u32> = (0..32u32).filter_map(|lane| mem.get(&(OUT + 4 * u64::from(lane))).copied()).collect();
        assert_eq!(stored, vec![u32::MAX; 32], "{what}: every lane stores exec_lo, still all ones");
    }
}

#[test]
fn a_gfx12_scalar_bit_search_takes_the_ballot_only_in_native_64_lane_subgroups() {
    for name in ["s_ff1_i32_b64", "s_ff0_i32_b64", "s_flbit_i32_b64"] {
        let mut words = asm(name, Some(Arg::S(4)), &[Arg::S(2)]);
        words.push(S_ENDPGM);
        let code = words_to_bytes(&words);
        let ballot_finds = |wave64: super::Wave64| {
            let opts = ShaderOptions {
                target: Target { gfx: HostGfx::Gfx12, wave64, ..Target::default() },
                strip_custom_ext_for_validation: true,
                ..ShaderOptions::default()
            };
            let compiled = checked(&code, &opts);
            spirv_insts(&compiled.words)
                .iter()
                .filter(|(op, _)| matches!(*op, OP_GROUP_NON_UNIFORM_BALLOT_FIND_LSB | OP_GROUP_NON_UNIFORM_BALLOT_FIND_MSB))
                .count()
        };
        // Control: in the host's own 64-lane subgroups one ballot sees both words.
        assert_eq!(ballot_finds(super::Wave64::Native), 1, "{name}");
        // Violation: a paired 32-lane subgroup's ballot would see the low word alone.
        assert_eq!(ballot_finds(super::Wave64::Paired), 0, "{name}");
    }
}

#[test]
fn split_utof_is_gated_on_target_fact_and_matches_interpreter() {
    use crate::harness::instructions::{Reference, Runs, Start};

    const OUT: u64 = 0x2000_0000;
    let cvt = asm("v_cvt_f32_u32", Some(Arg::V(1)), &[Arg::V(0)]);
    let sdwa_cvt = |sel: u32, sext: bool| -> Vec<u32> {
        vec![0x7e02_0cf9, (6 << 8) | (sel << 16) | (u32::from(sext) << 19)]
    };

    // Opcode gating: default Target (RADV) emits one `OpConvertUToF`; `split_utof` splits into
    // two 16-bit `OpConvertUToF`s so upstream `OpBitFieldSExtract` cannot fold into it.
    let gate_code = words_to_bytes(&[sdwa_cvt(0, true).as_slice(), &[S_ENDPGM]].concat());
    for (split_utof, converts) in [(false, 1), (true, 2)] {
        let target = Target { split_utof, ..Target::default() };
        let compiled = checked(&gate_code, &ShaderOptions { target, strip_custom_ext_for_validation: true, ..ShaderOptions::default() });
        assert_eq!(count_op(&compiled.words, OP_CONVERT_U_TO_F), converts);
    }

    // Bit-exactness across boundary u32 values (including ties-to-even rounding edges) and
    // across all 6 sub-dword SDWA sels with `sext` true/false.
    let target = Target { split_utof: true, ..Target::default() };
    let opts = ShaderOptions { target, strip_custom_ext_for_validation: true, ..single_wave32() };
    let agrees = |op: &[u32], src0: u32, what: String| {
        let want = Reference.run(&program(&[op.to_vec()]), &Start { v: vec![(0, [src0; 64])], ..Start::default() }).unwrap().v[1][0];
        let compiled = checked(&program(&[v_mov(0, src0), op.to_vec(), address(6, OUT), global_store(6, 1, 0)]), &opts);
        let mut mem = HashMap::new();
        eval_spirv_lane0(&compiled.words, &mut mem);
        assert_eq!(mem[&OUT], want, "{what}");
    };
    for val in [0u32, 1, 0x0000_ffff, 0x0001_0000, 0x00ff_ffff, 0x0100_0001, 0x0100_0003, 0x7fff_ffff, 0x8000_0000, 0xffff_ff00, 0xffff_ff80, 0xffff_ffff] {
        agrees(&cvt, val, format!("v_cvt_f32_u32({val:#010x})"));
    }
    for sel in 0..=5u32 {
        for sext in [true, false] {
            agrees(&sdwa_cvt(sel, sext), 0x80ff_7f01, format!("sdwa cvt sel={sel} sext={sext}"));
        }
    }
}

#[test]
fn empty_then_non_empty_else_if_elides_empty_arm_and_validates() {
    // Forward `s_cbranch_scc1 +1` jumps straight to the merge block (`taken == merge`),
    // producing a `Region::If` with an empty `then` arm and a non-empty `else` arm.
    // The emitter must branch directly `(cond ? merge : else_lbl)` without an empty `then` block.
    const OUT: u64 = 0x2000_0000;
    let make = |s0_val: u32| {
        let mut words = Vec::new();
        words.extend(s_mov(0, s0_val));
        words.extend(v_mov(1, 10));
        words.extend(asm("s_cmp_eq_u32", None, &[Arg::S(0), Arg::Code(128)]));
        let else_arm = v_mov(1, 42);
        words.push(0xBF85_0000 | (else_arm.len() as u32)); // s_cbranch_scc1 +len -> skip fallthrough to merge
        words.extend(else_arm);
        words.extend(address(6, OUT));
        words.extend([0xDC70_8000, 0x007D_0106]); // global_store_dword v[6:7], v1, off
        words.push(S_ENDPGM);
        words_to_bytes(&words)
    };
    let opts = ShaderOptions {
        vgprs: 8,
        strip_custom_ext_for_validation: true,
        ..single_wave32()
    };
    for (s0_val, want) in [(0u32, 10u32), (1u32, 42u32)] {
        let compiled = checked(&make(s0_val), &opts);
        let mut mem = HashMap::new();
        eval_spirv_lane0(&compiled.words, &mut mem);
        assert_eq!(mem[&OUT], want, "s0={s0_val}");
    }
}

#[test]
fn indexed_packed_b5g5r5a1_uav_load_and_store_are_exact() {
    use super::indexed_abi::*;
    let compile = |from: u32, to: u32, d16: bool| {
        let mut words = Vec::new();
        for (reg, class) in [(8, from), (16, to)] {
            let handle = encode_image_handle(SDIM_2D, class, true, false, 7, 0);
            for (i, &val) in handle[..2].iter().enumerate() {
                words.extend([0xBE80_03FF + ((reg + i as u32) << 16), val]);
            }
        }
        let bit = u32::from(d16) << 31;
        words.extend([0xF000_0F08, bit | 0x0002_0804, 0xF020_0F08, bit | 0x0004_0804, S_ENDPGM]);
        let opts = ShaderOptions { target: Target { descriptors: super::Descriptors::Indexed, ..Target::default() }, ..ShaderOptions::default() };
        let compiled = checked(&words_to_bytes(&words), &opts);
        compiled.words
    };
    let run = |words: &[u32], input: [u32; 4]| {
        let mut mem = HashMap::from([(0, input[0]), (1, input[1]), (2, input[2]), (3, input[3])]);
        eval_spirv_lane0(words, &mut mem);
        [mem[&4], mem[&5], mem[&6], mem[&7]]
    };

    let unpack_f32 = compile(UAV_B5G5R5A1, NUM_F32, false);
    for c in 0u32..32 {
        let packed = (c << 10) | ((31 - c) << 5) | c | ((c & 1) << 15);
        let exact = |v: u32| ((f64::from(v) / 31.0) as f32).to_bits();
        let want = [exact(c), exact(31 - c), exact(c), ((c & 1) as f32).to_bits()];
        assert_eq!(run(&unpack_f32, [packed, 0, 0, 0]), want, "code {c}");
    }

    let unpack_d16 = compile(UAV_B5G5R5A1, NUM_F32, true);
    assert_eq!(
        run(&unpack_d16, [0x83ff, 0, 0, 0]),
        [0.0f32, 1.0, 1.0, 1.0].map(f32::to_bits)
    );

    let pack_f32 = compile(NUM_F32, UAV_B5G5R5A1, false);
    assert_eq!(
        run(&pack_f32, [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5].map(f32::to_bits)),
        [0x03e0, 0, 0, 0]
    );
    assert_eq!(
        run(&pack_f32, [0.0f32, -1.0, 1.5, 1.0].map(f32::to_bits)),
        [0x801f, 0, 0, 0]
    );

    let pack_d16 = compile(NUM_F32, UAV_B5G5R5A1, true);
    assert_eq!(
        run(&pack_d16, [1.0f32, 0.5, 0.0, 1.0].map(f32::to_bits)),
        [0xfe00, 0, 0, 0]
    );
}

const SLOT_BASE: u64 = 0x4200_0000;
const SLOT_OFF: u32 = 0x40;
const SLOT_OFF_B: u32 = 0x200;
const SLOT_WAIT: u32 = 0xBF8C_0000; // s_waitcnt 0
const SLOT_CMP: u32 = 0xBF06_8004; // s_cmp_eq_u32 s4, 0 (scc set when the condition word is 0)

/// Eight words whose word3 has the given type in its top nibble.
fn computed_slot_words(seed: u32, ty: u32) -> [u32; 8] {
    let mut w: [u32; 8] = std::array::from_fn(|k| seed.wrapping_mul(0x9E37_79B1).wrapping_add(0x1234_5 * (k as u32 + 1)) | 1);
    w[3] = (ty << 28) | (w[3] & 0x0FFF_FFFF);
    w
}

/// `s_load_dwordx8/x16 s[16:], s[0:1], soffset` with an immediate offset.
fn slot_load(dwords: u32, soffset: u32, imm: u32) -> Vec<u32> {
    vec![0xF400_0000 | ((if dwords == 8 { 3 } else { 4 }) << 18) | (16 << 6), (soffset << 25) | imm]
}

/// `image_sample v[0:3], v[4:5], s[rsrc:rsrc+7], s[8:11]`.
fn slot_image(rsrc: u32) -> Vec<u32> {
    vec![0xF080_0F08, ((rsrc / 4) << 16) | (2 << 21) | 4]
}

/// `s_mov_b32 s5, k`: marks which arm ran.
fn slot_mark(k: u32) -> u32 {
    0xBE85_0380 + k
}

/// `s_mov_b32 s[16..24], words` (an image T# put there by plain moves).
fn slot_preset(w: &[u32; 8]) -> Vec<u32> {
    (0..8).flat_map(|k| [0xBE80_03FF | ((16 + k as u32) << 16), w[k]]).collect()
}
/// The load of slot A by s2 (or a constant offset), `between`, then the sample on the T# at
/// s[16 + 8 * half:] (`r128`: a 128-bit one).
fn slot_straight(dwords: u32, by_sgpr: bool, half: u32, r128: bool, between: &[u32]) -> Vec<u32> {
    let load = if by_sgpr { slot_load(dwords, 2, 0) } else { slot_load(dwords, 125, SLOT_OFF) };
    let mut image = slot_image(16 + 8 * half);
    image[0] |= u32::from(r128) << 15;
    [load, vec![SLOT_WAIT], between.to_vec(), image].concat()
}

/// Runs `code` with slot A (16 words) at `s[0:1] + s2`, slot B at `+ s3` and the branch condition in
/// s4, then stores `s<stored>` (the T#'s word 3, the marker, or the loop count). Returns what the
/// sample received and the stored word.
fn computed_slot_flow(gfx: HostGfx, code: &[u32], stored: u32, cond: u32, a: &[u32], b: &[u32]) -> ([u32; 8], u32) {
    const OUT: u64 = 0x4300_0000;
    let mut words = code.to_vec();
    words.extend([
        0x7E08_0200 | stored, // v_mov_b32 v4, s<stored>
        0x7E04_02FF, OUT as u32, // v_mov_b32 v2, OUT
        0x7E06_0280, // v_mov_b32 v3, 0
        0xDC70_8000, 0x007D_0402, // global_store_dword v[2:3], v4, off
        S_ENDPGM,
    ]);
    let opts = ShaderOptions { target: Target { gfx, ..Target::default() }, ..ShaderOptions::default() };
    let shader = translate_gfx10_to_spirv(&words_to_bytes(&words), &opts).unwrap();
    let sgprs: [u32; 16] = std::array::from_fn(|k| [SLOT_BASE as u32, (SLOT_BASE >> 32) as u32, SLOT_OFF, SLOT_OFF_B, cond].get(k).copied().unwrap_or(0));
    let slots = [(SLOT_BASE + u64::from(SLOT_OFF), a), (SLOT_BASE + u64::from(SLOT_OFF_B), b)];
    let mut mem: HashMap<u64, u32> = words_at(&slots).into_iter().collect();
    eval_spirv_lane0_traced_with_push(&shader.words, &sgprs, &mut mem);
    (std::array::from_fn(|k| mem[&(SAMPLE_TAP + 4 * k as u64)]), mem.get(&OUT).copied().unwrap_or(0xDEAD_DEAD))
}

/// Control-flow shapes: (name, code, condition, marker the evaluator must end with, run-time slot (0 = A, 1 = B)
/// and word offset in it that the image at the end reads). In the loop the tap is the second iteration's sample.
fn computed_slot_shapes() -> Vec<(&'static str, Vec<u32>, u32, u32, usize, usize)> {
    let cat = |parts: &[&[u32]]| parts.concat();
    let (a, b) = (slot_load(8, 2, 0), slot_load(8, 3, 0));
    let img = slot_image(16);
    let wait = [SLOT_WAIT];
    let image_arms = |taken: u32| {
        // load; cmp; branch; F: mark 1, image, jump over T; T: mark 2, image
        let code = cat(&[&a, &wait, &[SLOT_CMP, 0xBF85_0004, slot_mark(1)], &img, &[0xBF82_0003, slot_mark(2)], &img]);
        ("image in the arm that runs", code, taken, 2 - taken, 0, 0)
    };
    let after_if = |cond: u32| {
        // load; cmp; branch over an arm that only marks; image after the merge
        let code = cat(&[&a, &wait, &[SLOT_CMP, 0xBF85_0001, slot_mark(1)], &img]);
        ("after an if whose arm leaves the T# alone", code, cond, cond, 0, 0)
    };
    let per_arm = |cond: u32| {
        // cmp; branch; F: load A, mark 1, jump; T: load B, mark 2; merge: image
        let code = cat(&[&[SLOT_CMP, 0xBF85_0005], &a, &wait, &[slot_mark(1), 0xBF82_0004], &b, &wait, &[slot_mark(2)], &img]);
        ("a different load in each arm", code, cond, 2 - cond, (1 - cond) as usize, 0)
    };
    let preset = slot_preset(&computed_slot_words(77, 9));
    let one_arm = {
        // image words moved in; cmp; the fall-through arm loads; image after the merge
        let code = cat(&[&preset, &[SLOT_CMP, 0xBF85_0004], &a, &wait, &[slot_mark(1)], &img]);
        ("load in one arm, other words left by the other", code, 1, 1, 0, 0)
    };
    let looped = {
        // preset words; L: image, load, wait, s_add_u32 s5, s5, 1; s_cmp_lg_u32 s5, s4; s_cbranch_scc1 L
        let code = cat(&[&preset, &img, &a, &wait, &[0x8005_8105, 0xBF07_0405, 0xBF85_FFF8]]);
        ("load after the image inside a loop", code, 2, 2, 0, 0)
    };
    let x16 = |half: u32| {
        let code = cat(&[&slot_load(16, 2, 0), &wait, &[0xBF82_0000], &slot_image(16 + 8 * half)]);
        ("x16 upper or lower half in a later block", code, 0, 0, 0, 8 * half as usize)
    };
    vec![image_arms(0), image_arms(1), after_if(0), after_if(1), per_arm(0), per_arm(1), one_arm, looped, x16(0), x16(1)]
}

/// The slot contents for a run: A holds two T#s of type `ty` (x16), B one more.
fn computed_slot_slots(ty: u32) -> (Vec<u32>, Vec<u32>) {
    ([computed_slot_words(91, ty), computed_slot_words(92, ty)].concat(), computed_slot_words(93, ty).to_vec())
}

/// Words loaded into a computed slot that are no image's give the sample a null T#, straight or loaded
/// in an earlier block; the SGPRs keep them.
#[test]
fn regression_computed_slot_non_image_words_give_a_null_t_sharp() {
    let straight = |dwords, half| slot_straight(dwords, true, half, false, &[]);
    for (seed, ty) in [(1, 0), (2, 3), (3, 7), (4, 0), (5, 7)] {
        let w = computed_slot_words(seed, ty);
        assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &straight(8, 0), 19, 0, &w, &[]), ([0; 8], w[3]), "type {ty} seed {seed}: words {w:#x?}");
    }
    for w in [[0x9a3c_5000, 0x0000_0009, 0x0001_2c40, 0x3101_4fac, 0, 0, 0, 0], [0x0001_18b9, 0, 0, 0, 0, 0, 0, 0]] {
        assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &straight(8, 0), 19, 0, &w, &[]).0, [0; 8]);
    }
    for half in [0, 1] {
        for (seed, ty) in [(11, 0), (12, 5), (13, 7)] {
            let (t, other) = (computed_slot_words(seed, ty), computed_slot_words(seed + 50, 12));
            let w = if half == 0 { [t, other].concat() } else { [other, t].concat() };
            assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &straight(16, half), 19, 0, &w, &[]), ([0; 8], w[3]), "half {half} type {ty}");
        }
    }
    let mut not_null = vec![];
    for ty in [0, 3, 7] {
        let (a, b) = computed_slot_slots(ty);
        for (name, code, cond, marker, _, off) in computed_slot_shapes() {
            let (got, ran) = computed_slot_flow(HostGfx::Gfx10_1, &code, 5, cond, &a, &b);
            assert_eq!(ran, marker, "{name} cond {cond}: the evaluator took another path");
            if got != [0; 8] {
                not_null.push(format!("{name} cond {cond} offset {off} type {ty}: {got:#x?}"));
            }
        }
    }
    assert!(not_null.is_empty(), "{} rows kept the loaded words: {not_null:#?}", not_null.len());
}

/// Image words, and every word a program moves in or rewrites, loads at a constant offset, takes on
/// another generation or samples as an R128 T#, reach the sample as they are.
#[test]
fn guard_computed_slot_words_that_are_not_nulled_arrive_unchanged() {
    let run = |gfx, code: &[u32], a: &[u32]| computed_slot_flow(gfx, code, 19, 0, a, &[]);
    let straight = |dwords, half| slot_straight(dwords, true, half, false, &[]);
    for (seed, ty) in [(21, 8), (22, 9), (23, 15), (24, 12)] {
        let w = computed_slot_words(seed, ty);
        assert_eq!(run(HostGfx::Gfx10_1, &straight(8, 0), &w).0, w, "x8 type {ty}");
        let other = computed_slot_words(seed + 50, 2);
        for half in [0, 1] {
            let all = if half == 0 { [w, other].concat() } else { [other, w].concat() };
            assert_eq!(run(HostGfx::Gfx10_1, &straight(16, half), &all).0, w, "x16 half {half} type {ty}");
        }
    }
    let w = computed_slot_words(31, 3);
    for gfx in [HostGfx::Gfx10_3, HostGfx::Gfx11] {
        assert_eq!(run(gfx, &straight(8, 0), &w).0, w, "{gfx:?}");
    }
    // GFX12 lays words 1 and 3 out differently; the others are the same in both layouts.
    let got = run(HostGfx::Gfx12, &straight(8, 0), &w).0;
    for k in [0, 2, 4, 5, 6, 7] {
        assert_eq!(got[k], w[k], "word {k} on GFX12");
    }
    for (seed, ty) in [(41, 0), (42, 5), (43, 7)] {
        let w = computed_slot_words(seed, ty);
        assert_eq!(run(HostGfx::Gfx10_1, &slot_straight(8, false, 0, false, &[]), &w).0, w);
    }
    let w = computed_slot_words(51, 2);
    assert_eq!(run(HostGfx::Gfx10_1, &straight(8, 0), &w).1, w[3], "s19 reaches the store");
    let mut expected = w;
    expected[0] = 0x0BAD_F00D;
    let mov = [0xBE90_03FF, 0x0BAD_F00D]; // s_mov_b32 s16, 0x0bad_f00d
    assert_eq!(run(HostGfx::Gfx10_1, &slot_straight(8, true, 0, false, &mov), &w).0, expected);
    let w = computed_slot_words(61, 1);
    assert_eq!(run(HostGfx::Gfx10_1, &slot_straight(8, true, 0, true, &[]), &w).0[..4], w[..4]);

    // The same across blocks.
    for ty in [8, 9, 12, 15] {
        let (a, b) = computed_slot_slots(ty);
        for (name, code, cond, marker, slot, off) in computed_slot_shapes() {
            let supplied = if slot == 0 { &a } else { &b };
            let got = computed_slot_flow(HostGfx::Gfx10_1, &code, 5, cond, &a, &b);
            assert_eq!(got, (supplied[off..off + 8].try_into().unwrap(), marker), "{name} cond {cond} type {ty}");
        }
    }
    // One pass of the loop: the sample runs before the load and sees the moved-in image words.
    let (a, b) = computed_slot_slots(3);
    let looped = computed_slot_shapes().remove(7).1;
    assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &looped, 5, 1, &a, &b), (computed_slot_words(77, 9), 1));
    let block = |load: Vec<u32>, between: &[u32]| [load, vec![SLOT_WAIT, 0xBF82_0000], between.to_vec(), slot_image(16)].concat();
    let rewritten = block(slot_load(8, 2, 0), &[0xBE90_03FF, 0x0BAD_F00D, 0xBF82_0000]);
    assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &rewritten, 5, 0, &computed_slot_words(51, 2), &[]).0, expected);
    let w = computed_slot_words(52, 4);
    assert_eq!(computed_slot_flow(HostGfx::Gfx10_1, &block(slot_load(8, 125, SLOT_OFF), &[]), 5, 0, &w, &[]).0, w);
    let w = computed_slot_words(53, 4);
    assert_eq!(computed_slot_flow(HostGfx::Gfx10_3, &block(slot_load(8, 2, 0), &[]), 5, 0, &w, &[]).0, w);
}

#[test]
fn fast_lds_requires_clean_lanes() {
    let opts = ShaderOptions::default();
    let check = ShaderOptions { card_check: Some(0x1000), ..ShaderOptions::default() };
    let range = ShaderOptions { card_range: Some((1, 2)), ..ShaderOptions::default() };

    for (name, options, halves, plain, rq_active, expected) in [
        ("plain", &opts, false, true, false, true),
        ("wave halves", &opts, true, true, false, false),
        ("instrumented", &opts, false, false, false, false),
        ("ray query", &opts, false, true, true, false),
        ("card check", &check, false, true, false, false),
        ("card range", &range, false, true, false, false),
    ] {
        assert_eq!(super::lower::clean_lanes(options, halves, plain, rq_active), expected, "{name}");
    }
}

#[test]
fn fast_lds_gates_and_ray_nodes_cover_amd_and_nvidia_exclusions() {
    use crate::{Addresses, Descriptors, RayNodes, Wave64};

    let amd = Target { ray_nodes: RayNodes::Structures, ..Target::default() };
    let indexed = Target { descriptors: Descriptors::Indexed, ..amd };
    let gfx11 = Target { gfx: HostGfx::Gfx11, ..amd };
    let nvidia = Target {
        descriptors: Descriptors::Indexed,
        addresses: Addresses::Rebased,
        wave64: Wave64::Paired,
        ray_nodes: RayNodes::Lowered,
        nvidia_shapes: true,
        ..Target::default()
    };

    let wave32 = (true, false, false);
    let wave64 = (false, false, false);
    let paired_wave64 = (false, true, false);
    let paired_quads = (false, true, true);
    for (name, target, clean, (plain_wave32, paired, quads), expected) in [
        ("AMD wave32", amd, true, wave32, (true, true)),
        ("AMD wave64", amd, true, wave64, (false, true)),
        ("AMD indexed", indexed, true, wave32, (false, false)),
        ("GFX11", gfx11, true, wave32, (true, true)),
        ("AMD instrumented", amd, false, wave32, (false, false)),
        ("NVIDIA wave32", nvidia, true, wave32, (true, false)),
        ("NVIDIA paired", nvidia, true, paired_wave64, (false, true)),
        ("NVIDIA unpaired", nvidia, true, wave64, (false, false)),
        ("NVIDIA quads", nvidia, true, paired_quads, (false, false)),
        ("NVIDIA instrumented", nvidia, false, paired_wave64, (false, false)),
    ] {
        let gates = super::lower::fast_lds_gates(&target, clean, plain_wave32, paired, quads);
        assert_eq!(gates, expected, "{name}");
    }

    for (target, expected) in [
        (amd, true),
        (Target { ray_nodes: RayNodes::Lowered, ..amd }, false),
        (Target { ray_nodes: RayNodes::Native, ..amd }, false),
        (Target { ray_nodes: RayNodes::Structures, ..nvidia }, true),
        (nvidia, true),
        (Target { ray_nodes: RayNodes::Native, ..nvidia }, false),
    ] {
        assert_eq!(super::lower::fast_lds_ray_nodes(&target), expected, "{target:?}");
    }
}

#[test]
fn tree_endpoints_send_the_secondary_weight_to_the_last_live_slot() {
    use Arg::{Lit, S, V};
    const OUT: u64 = 0x1_0000_1000;
    let mut body = Vec::new();
    for (dst, src) in [(S(18), S(1)), (S(101), S(2)), (V(3), S(3)), (V(9), Lit(OUT as u32)), (V(10), Lit(1))] {
        let op = if matches!(dst, S(_)) { "s_mov_b32" } else { "v_mov_b32" };
        body.extend(assemble(op, Some(dst), &[src], Mods::default()).unwrap());
    }
    for at in [0x34d0, 0x70f0] {
        body.resize(at / 4, 0xbf80_0000);
        body.extend(assemble("v_mov_b32", Some(V(8)), &[V(3)], Mods::default()).unwrap());
        body.extend([0xdc70_8000, 0x007d_0809]);
        body.extend(assemble("v_mov_b32", Some(V(9)), &[Lit(OUT as u32 + 4)], Mods::default()).unwrap());
    }
    let opts = ShaderOptions {
        stage: ShaderStage::Compute, workgroup_size: [64, 1, 1], wave64: true,
        child_fade: true, ..ShaderOptions::default()
    };
    let compiled = translate_gfx10_to_spirv(&program(&[body]), &opts).unwrap();
    assert_spirv_valid(&compiled.as_bytes());
    for (scale, last, width, slot, primary, secondary) in [
        (1.0f32, 3, -0.0f32, 1, 1, 1), (1., 3, -0., 0, 0, 0),
        (2., 3, -0., 0, 0, 2), (5., 3, -0., 1, 3, 3), (10., 2, -0., 0, 0, 1),
        (10., 1, -0., 0, 0, 0), (5., 3, 0., 0, 0, 0), (2., 3, 20., 1, 1, 1),
    ] {
        let mut push = [0; 64];
        push[super::TREE_FADE_WORD as usize] = scale.to_bits();
        push[1..4].copy_from_slice(&[last, width.to_bits(), slot]);
        let mut mem = HashMap::new();
        let undefined = simt::rounded_lane_zero(&compiled.words, &push, &mut mem).undefined;
        assert!(undefined.is_empty());
        assert_eq!((mem[&OUT], mem[&(OUT + 4)]), (primary, secondary));
    }
}
