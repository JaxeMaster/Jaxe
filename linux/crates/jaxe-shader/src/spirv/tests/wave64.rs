use std::collections::HashMap;

use crate::harness::asm::{Arg, Mods, assemble};

use super::super::{ShaderOptions, ShaderStage, Target, Wave64, translate_gfx10_to_spirv};
use super::{Item, address, asm, checked, console_lanes, global_store, link, s_mov, simt, simt_lanes, sop1, sop2, sopc, sopp, store_by_lane, v_mov, vop1, vop2, vopc, words_to_bytes};

const S_ENDPGM: u32 = 0xBF81_0000;
const OUT: u64 = 0x2000_0000;

/// Each lane's `regs` stored at `OUT` on, `4 * regs.len()` rounded up to a power of two apart,
/// through `v[addr:addr+1]`.
fn store_regs(addr: u8, regs: &[u8]) -> Vec<u32> {
    let shift = (4 * regs.len()).next_power_of_two().trailing_zeros() as u16;
    let mut w = asm("v_lshlrev_b32", Some(Arg::V(addr)), &[Arg::Code(128 + shift), Arg::V(0)]);
    w.extend(asm("v_add_nc_u32", Some(Arg::V(addr)), &[Arg::Lit(OUT as u32), Arg::V(addr)]));
    w.extend(v_mov(addr + 1, (OUT >> 32) as u32));
    for (k, &reg) in regs.iter().enumerate() {
        w.extend(global_store(addr, reg, 4 * k as u32));
    }
    w
}

/// What `words` stores through [`store_regs`] for `regs`, run as a workgroup of `threads` over
/// `memory`, against those registers in the interpreter.
fn agrees(code: &[u8], words: &[u32], wave64: bool, threads: usize, memory: &[(u64, u32)], regs: &[usize], what: &str) {
    let want = console_lanes(code, wave64, threads, memory, regs);
    let stride = (4 * regs.len()).next_power_of_two() as u64;
    let mut mem: HashMap<u64, u32> = memory.iter().copied().collect();
    let stores = simt::run_workgroup(words, threads, &mut mem);
    assert_eq!(stores.len(), threads * regs.len(), "{what}: wrong destination count");
    for (k, (&reg, lanes)) in regs.iter().zip(want).enumerate() {
        for (lane, value) in lanes.into_iter().enumerate() {
            let at = OUT + stride * lane as u64 + 4 * k as u64;
            assert_eq!((stores.get(&at), mem.get(&at)), (Some(&1), Some(&value)), "{what}: lane {lane}, v{reg}");
        }
    }
}

/// Wave32 compute on NVIDIA's shapes.
fn nvidia32(vgprs: u16) -> ShaderOptions {
    ShaderOptions { vgprs, target: Target { nvidia_shapes: true, ..Target::default() }, ..super::single_wave32() }
}

/// Paired wave64 compute on NVIDIA's shapes.
fn nvidia_paired() -> ShaderOptions {
    ShaderOptions { vgprs: 10, target: Target { nvidia_shapes: true, ..paired_target() }, ..ShaderOptions::default() }
}

#[test]
fn paired_mbcnt_counts_each_half_relative_to_its_wave() {
    let code = words_to_bytes(&[
        asm("v_mbcnt_lo_u32_b32", Some(Arg::V(4)), &[Arg::Code(193), Arg::Code(128)]),
        asm("v_mbcnt_hi_u32_b32", Some(Arg::V(7)), &[Arg::Code(193), Arg::Code(128)]),
        store_regs(8, &[4, 7]),
        vec![S_ENDPGM],
    ].concat());
    let module = checked(&code, &ShaderOptions { workgroup_size: [128, 1, 1], target: paired_target(), ..ShaderOptions::default() });
    agrees(&code, &module.words, true, 128, &[], &[4, 7], "mbcnt");
}

fn paired_target() -> Target {
    Target {
        wave64: Wave64::Paired,
        ..Target::default()
    }
}

#[test]
fn paired_wave64_emulation_validates_single_multi_tail_and_ngg_mesh() {
    let words = [
        vopc(0xC1, 128 + 35, 0),                                          // v_cmp_lt_u32 vcc, 35, v0
        sop1(0x24, 6, 106),                                               // s_and_saveexec_b64 s[6:7], vcc
        vop1(0x02, 8, 256),                                               // v_readfirstlane_b32 s8, v0
        0xD400_0000 | (0x360 << 16) | 9, 256 | ((128 + 40) << 9),         // v_readlane_b32 s9, v0, 40
        0xD400_0000 | (0x361 << 16) | 1, 8 | ((128 + 45) << 9),           // v_writelane_b32 v1, s8, 45
        0xD400_0000 | (0x365 << 16) | 2, 193 | (128 << 9),                // v_mbcnt_lo_u32_b32 v2, -1, 0
        0xD400_0000 | (0x366 << 16) | 2, 193 | ((256 + 2) << 9),          // v_mbcnt_hi_u32_b32 v2, -1, v2
        0xD800_0000 | (0x035 << 18) | 0x801B, 3 << 24,                    // ds_swizzle_b32 v3, v0
        0xD800_0000 | (0x0B3 << 18), (1 << 8) | (4 << 24),                // ds_bpermute_b32 v4, v0, v1
        0xD800_0000 | (0x0B2 << 18), (1 << 8) | (5 << 24),                // ds_permute_b32 v5, v0, v1
        0xD800_0000 | (0x03E << 18), 6 << 24,                             // ds_append v6
        sop1(0x0A, 10, 126),                                              // s_wqm_b64 s[10:11], exec
        S_ENDPGM,
    ];
    let code = words_to_bytes(&words);

    for (wg, dispatch_threads) in [
        ([64, 1, 1], false),
        ([128, 1, 1], false),
        ([96, 1, 1], false),
        ([48, 1, 1], false),
        ([128, 1, 1], true),
    ] {
        checked(&code, &ShaderOptions { workgroup_size: wg, lds_bytes: 4096, dispatch_threads, target: paired_target(), ..ShaderOptions::default() });
    }
    checked(&code, &ShaderOptions { ngg_es_verts: 64, lds_bytes: 4096, ..mesh_opts(128) });
}

/// A paired mesh program's options.
fn mesh_opts(threads: u32) -> ShaderOptions {
    ShaderOptions {
        stage: ShaderStage::Mesh,
        workgroup_size: [threads, 1, 1],
        mesh_max_vertices: threads,
        mesh_max_primitives: threads,
        target: paired_target(),
        ..ShaderOptions::default()
    }
}

#[test]
fn paired_ngg_publishes_proven_counts_before_allocating_mesh_outputs() {
    use super::super::{cfg::Cfg, flat_local_size, lower, ops::*, rayquery, task, wave64::Wave64Vars};
    use Item::{Br, I, L};
    let barrier = sopp(10, 0);
    let wait = sopp(12, 0);
    let dep = sopp(0x23, 0);
    let first = sop1(4, 126, 129);
    let all = sop1(4, 126, 193);
    let write = |v: u32, offset: u32| vec![0xd834_0000 | offset, v << 8 | 1];
    let read = |v: u32, offset: u32| vec![0xd8d8_0000 | offset, v << 24 | 1];
    let zero = vop1(1, 1, 128);
    let code = words_to_bytes(&link(&[
        // Broadcast the group number through LDS byte 8.
        I(vec![first, sop2(0xe, 10, 3, 255), 0x0f00_0000]), Br(5, "reader"),
        I(vec![vop2(0x16, 5, 135, 5), zero]), I(write(5, 8)), I(vec![dep, barrier]), Br(2, "counts"),
        L("reader"), I(vec![barrier, zero]), I(read(5, 8)),
        // s11 = 6 vertices, s12 = 2 primitives. v0 numbers lanes across both waves.
        L("counts"), I(vec![
            sop2(0x27, 10, 3, 255), 0x40018, sop2(0x1e, 13, 10, 134),
            sop2(0xe, 11, 133, 255), 127, sop2(0, 11, 11, 129),
            sop2(0xe, 12, 129, 255), 127, sop2(0, 12, 12, 129), all,
        ]),
        I(asm("v_mbcnt_lo_u32_b32", Some(Arg::V(0)), &[Arg::Code(193), Arg::S(13)])),
        I(asm("v_mbcnt_hi_u32_b32", Some(Arg::V(0)), &[Arg::Code(193), Arg::V(0)])),
        // Triangle (1, 2, 7) clamps to (1, 2, 5). All position components use v7 = 1.0.
        I(vec![vop1(1, 4, 129), vop1(1, 5, 130), vop1(1, 6, 135), vop1(1, 7, 242)]),
        Br(2, "exchange"),
        L("exchange"), I(vec![barrier, sopc(0, 10, 128)]), Br(4, "receive"),
        I(vec![first, vop1(1, 2, 12), zero, vop1(1, 3, 11)]),
        I(write(2, 0)), I(write(3, 4)),
        I(vec![all, dep, barrier, sop2(0x1e, 8, 12, 140), sop2(0x10, 124, 8, 11), sopp(16, 9)]),
        Br(2, "vertices"),
        L("receive"), I(vec![barrier, first, zero]), I(read(2, 0)), I(read(3, 4)),
        I(vec![wait, vop1(2, 12, 258), wait, vop1(2, 11, 259), all]),
        L("vertices"), I(vec![vopc(0x94, 11, 0)]), Br(8, "primitives"),
        I(vec![0xf800_08cf, 0x0707_0707]),
        L("primitives"), I(vec![all, vopc(0x94, 12, 0)]), Br(8, "end"),
        I(vec![sop2(0, 11, 11, 193), vop2(0x13, 4, 11, 4), vop2(0x13, 5, 11, 5), vop2(0x13, 6, 11, 6)]),
        I(asm("v_lshl_or_b32", Some(Arg::V(4)), &[Arg::V(5), Arg::Code(138), Arg::V(4)])),
        I(asm("v_lshl_or_b32", Some(Arg::V(4)), &[Arg::V(6), Arg::Code(148), Arg::V(4)])),
        I(vec![0xf800_0141, 4]), L("end"),
    ]));
    let opts = ShaderOptions {
        target: Target { nvidia_shapes: true, uniform_mesh_outputs: true, ..paired_target() },
        ngg_es_verts: 128,
        lds_bytes: 12,
        ..mesh_opts(128)
    };
    let module = checked(&code, &opts);
    super::validate_spirv(&module.as_bytes(), "vulkan1.4").unwrap();
    let trace = simt::run(&simt::prepare(&module.words), Some(128), &[], 0, &mut HashMap::new());
    assert_eq!(trace.mesh_outputs.len(), 128);
    for counts in trace.mesh_outputs {
        assert_eq!(counts, [6, 2]);
    }

    for (builtin, lanes, value) in [
        (BUILTIN_POSITION, 6, vec![1.0f32.to_bits(); 4]),
        (BUILTIN_PRIMITIVE_TRIANGLE_INDICES_EXT, 2, vec![1, 2, 5]),
        (BUILTIN_CULL_PRIMITIVE_EXT, 2, vec![0]),
    ] {
        let expected: Vec<_> = (0..lanes).map(|i| (i, i, value.clone())).collect();
        assert_eq!(trace.mesh_stores.get(&builtin), Some(&expected), "builtin {builtin}");
    }

    // Earlier guest barriers cannot publish the two count stores.
    let ops = super::spirv_insts(&module.words);
    let at = ops.iter().position(|&(op, _)| op == OP_SET_MESH_OUTPUTS_EXT).unwrap();
    let constant = |id| ops.iter().find(|&&(op, a)| op == OP_CONSTANT && a[1] == id).unwrap().1[2];
    for &count in ops[at].1 {
        let load = ops[..at].iter().position(|&(op, a)| op == OP_LOAD && a[1] == count).unwrap();
        let ptr = ops[load].1[2];
        let store = ops[..load].iter().rposition(|&(op, a)| op == OP_STORE && a[0] == ptr).unwrap();
        assert!(ops[store..load].iter().any(|&(op, a)| op == OP_CONTROL_BARRIER
            && constant(a[0]) == SCOPE_WORKGROUP && constant(a[1]) == SCOPE_WORKGROUP
            && constant(a[2]) == MEM_SEM_ACQUIRE_RELEASE | MEM_SEM_WORKGROUP_MEMORY));
    }

    // The unsplit CFG proves the counts but leaves the barriers inside the
    // exchange arms, so the uniform schedule cannot replace the exchange.
    let cfg = Cfg::build(&code, opts.wave64, opts.vgprs).unwrap();
    let proof = task::paired_mesh(&cfg, &opts).unwrap();
    let plan = task::analyze(&cfg, &code, &opts).unwrap();
    let rq = rayquery::Plan::default();
    let wave = Wave64Vars::analyze(&cfg, &opts, &rq);
    let deferred = lower::lower_program(
        &cfg, &opts, &plan, &rq, flat_local_size(&opts), wave, Some(proof), None,
    ).unwrap();
    let stats = translate_gfx10_to_spirv(&code, &ShaderOptions { mesh_statistics: true, ..opts }).unwrap();
    for module in [stats, deferred] {
        super::assert_spirv_valid(&module.as_bytes());
        super::validate_spirv(&module.as_bytes(), "vulkan1.4").unwrap();
        let mut ops = super::spirv_ops(&module.words);
        let max = ops.find(|&(op, a)| op == OP_CONSTANT && a[2] == 128).unwrap().1[1];
        let mut allocations = ops.filter(|&(op, _)| op == OP_SET_MESH_OUTPUTS_EXT);
        assert_eq!(allocations.next().expect("missing OpSetMeshOutputsEXT").1, [max, max]);
        assert!(allocations.next().is_none());
    }
}

/// Paired compute programs that stay valid: deferred ballots read as a mask, as data and through
/// an overlapping pair; LDS in one wave; a non-uniform `s_barrier` (cooperative yields) alone,
/// after a lane-spilled VGPR, with `dispatch_threads` and in 32 warps.
#[test]
fn paired_compute_programs_validate() {
    // v_cmpx_gt_u32 exec, 8, v0; s_cbranch_execz +1 over the s_barrier.
    let early_exit = [0x7DA8_0088, 0xBF88_0001, 0xBF8A_0000, S_ENDPGM];
    let readlane = [
        (0xD5 << 24) | (0x361 << 16) | 5, // v_writelane_b32 v5, s0, 0
        128 << 9,
        0x7E0A_0281, // v_mov_b32 v5, 1 (makes v5 non-pure lane reg)
        (0xD5 << 24) | (0x360 << 16) | 4, // v_readlane_b32 s4, v5, 0
        261 | (128 << 9),
    ];
    let readlane = [&readlane[..], &early_exit].concat();
    let rows: [(&[u32], u32, bool); 8] = [
        // v_cmpx_gt_u32 exec, 8, v0; v_cmp_gt_u32 vcc, 4, v0; then v_cndmask_b32 v2, v3, v4, vcc or v_mov_b32 v2, vcc_lo
        (&[0x7DA8_0088, 0x7D88_0084, 0x0204_0903, S_ENDPGM], 128, false),
        (&[0x7DA8_0088, 0x7D88_0084, 0x7E04_026A, S_ENDPGM], 128, false),
        // v_cmp_gt_u32 s[10:11], 4, v0; v_cmp_gt_u32 s[11:12], 5, v0; v_cndmask_b32 v2, v3, v4, s[10:11]
        (&[0x7DA8_0088, 0xD4C4_000A, (256 << 9) | 0x84, 0xD4C4_000B, (256 << 9) | 0x85, 0xD501_0002, (10 << 18) | (260 << 9) | 259, S_ENDPGM], 128, false),
        // ds_write_b32 v0, v1; ds_read_b32 v2, v0
        (&[0xD834_0000, 0x0000_0100, 0xD8D8_0000, 0x0200_0000, S_ENDPGM], 128, false),
        (&early_exit, 128, false),
        (&readlane, 128, false),
        (&early_exit, 128, true),
        (&early_exit, 1024, false),
    ];
    for (words, threads, dispatch_threads) in rows {
        checked(&words_to_bytes(words), &ShaderOptions { workgroup_size: [threads, 1, 1], dispatch_threads, target: paired_target(), ..ShaderOptions::default() });
    }
}

#[test]
fn paired_waterfall_loop_and_interleaved_swap_preserve_each_lane() {
    use Item::{Br, I, L};
    let words = link(&[
        I(vec![sop1(0x04, 6, 126), sop1(0x03, 16, 138), sop1(0x03, 18, 148)]),
        I(v_mov(2, 0)),
        I(v_mov(3, 0)),
        I(vec![vopc(0x91, 159, 0), sop1(0x04, 8, 126)]),
        L("waterfall"),
        I(vec![vop1(0x02, 10, 256), vopc(0xD2, 10, 0), vop1(0x01, 2, 10), sop1(0x3A, 8, 8)]),
        Br(0x05, "waterfall"),
        I(vec![sop1(0x04, 126, 6), sop1(0x04, 12, 126), sop1(0x03, 14, 128)]),
        Br(0x02, "header"),
        L("latch"),
        I(vec![sop1(0x04, 126, 12)]),
        L("header"),
        I(vec![sop2(0, 14, 14, 129), vopc(0x96, 14, 0), vop1(1, 3, 14), sop2(0x15, 12, 12, 126)]),
        Br(0x05, "latch"),
        I(vec![sop1(0x04, 126, 6), sop2(0x12, 16, 16, 18), sop1(0x03, 20, 135),
            sop2(0x12, 18, 16, 18), sop2(0x12, 16, 16, 18), sopp(0x0A, 0)]),
        I(vec![vop1(1, 4, 16), vop1(1, 5, 18), vop1(1, 6, 20)]),
        I(store_regs(8, &[2, 3, 4, 5, 6])),
    ]);
    let code = words_to_bytes(&words);
    let module = checked(&code, &ShaderOptions { user_sgpr_count: 4, ..mesh_opts(128) });
    agrees(&code, &module.words, true, 128, &[], &[2, 3, 4, 5, 6], "waterfall, loop, swap");
}

#[test]
fn paired_uniform_w64_plan_waterfall_address_carry_through_scc() {
    // 128-thread Wave64 mesh program shaped like `MS_VS_OctaSLODWind`: a lane-divergent top-level
    // `s_cbranch_execz` `If` whose arm holds a descriptor waterfall loop. The loop builds a 64-bit
    // address from the waterfall key and the high word reads the low word's carry through `src_scc`
    // (`s_add_u32 s13, 0, src_scc`) before an `s_load_dwordx4`. That carry depends only on the key,
    // so the arm is half-warp-local and the program must take `UniformW64Plan` (0 `OpSwitch`).
    let words: Vec<u32> = vec![
        sop1(0x04, 6, 126),          // 0: s_mov_b64 s[6:7], exec
        vop1(0x01, 1, 256),          // 1: v_mov_b32 v1, v0 (key = lid)
        vop1(0x01, 2, 128),          // 2: v_mov_b32 v2, 0
        vopc(0x91, 159, 0),          // 3: v_cmpx_lt_i32 exec, 31, v0 (lane-divergent)
        sopp(0x08, 12),              // 4: s_cbranch_execz +12 (-> word 17)
        sop1(0x04, 8, 126),          // 5: s_mov_b64 s[8:9], exec
        vop1(0x02, 10, 257),         // 6: v_readfirstlane_b32 s10, v1
        vopc(0xD2, 10, 1),           // 7: v_cmpx_eq_u32 exec, s10, v1
        sop2(0x00, 12, 0, 10),       // 8: s_add_u32 s12, s0, s10 (SCC = carry of the key)
        sop2(0x00, 13, 128, 253),    // 9: s_add_u32 s13, 0, src_scc
        0xF408_0706,                 // 10..11: s_load_dwordx4 s[28:31], s[12:13], 0
        0xFA00_0000,
        0xBF8C_C07F,                 // 12: s_waitcnt lgkmcnt(0)
        vop1(0x01, 2, 28),           // 13: v_mov_b32 v2, s28
        sop1(0x3A, 8, 8),            // 14: s_andn2_wrexec_b64 s[8:9], s[8:9]
        sopp(0x05, -10),             // 15: s_cbranch_scc1 -10 (-> word 6)
        sopp(0x00, 0),               // 16: s_nop 0
        sop1(0x04, 126, 6),          // 17: s_mov_b64 exec, s[6:7]
        sopp(0x0A, 0),               // 18: s_barrier
        vop1(0x01, 3, 2),            // 19: v_mov_b32 v3, v2
        S_ENDPGM,
    ];
    checked(&words_to_bytes(&words), &ShaderOptions { vgprs: 8, user_sgpr_count: 4, ngg_es_verts: 128, ..mesh_opts(128) });
}

/// `v2 = (v0 >> shift) + 7` for the lanes below `active`, through a uniform arm (`extra` in it) or
/// the waterfall of a mixed `v0 >> shift`, then a barrier.
fn all_equal_diamond(shift: u32, active: u32, extra: &[u32]) -> Vec<Item> {
    use Arg::{Code, Lit, S, V};
    use Item::{Br, I, L};
    // `v_min_u32 v10, v10, v10` with a row DPP control and `fi:1`.
    let dpp_min = |ctrl: u32| I(vec![0x2600_0000 | (10 << 17) | (10 << 9) | 0xFA, 0xFF00_0000 | (1 << 18) | (ctrl << 8) | 10]);
    let a = |name: &str, dst: Option<Arg>, src: &[Arg]| I(asm(name, dst, src));
    vec![
        a("s_mov_b64", Some(S(6)), &[S(126)]),
        a("v_lshrrev_b32", Some(V(1)), &[Lit(shift), V(0)]),
        a("v_mov_b32", Some(V(2)), &[Code(128)]),
        a("v_cmpx_gt_u32", None, &[Lit(active), V(0)]),
        Br(0x08, "skip"), // s_cbranch_execz
        a("s_mov_b64", Some(S(12)), &[S(126)]),
        a("v_readfirstlane_b32", Some(S(19)), &[V(1)]),
        a("v_cmp_ne_u32", None, &[S(19), V(1)]),
        Br(0x07, "mixed"), // s_cbranch_vccnz
        I(extra.to_vec()),
        a("v_mov_b32", Some(V(3)), &[S(19)]),
        a("v_readfirstlane_b32", Some(S(20)), &[V(3)]),
        a("v_mov_b32", Some(V(2)), &[S(20)]),
        a("v_add_nc_u32", Some(V(2)), &[Code(135), V(2)]),
        Br(0x02, "merge"), // s_branch
        L("mixed"),
        a("s_or_saveexec_b64", Some(S(50)), &[Code(193)]),
        a("v_cndmask_b32", Some(V(10)), &[Code(193), V(1), S(50)]),
        dpp_min(0xB1),
        dpp_min(0x4E),
        dpp_min(0x141),
        dpp_min(0x140),
        // v_permlanex16_b32 v11, v10, 0, 0
        I(vec![0xD778_0000 | 11, (0x80 << 18) | (0x80 << 9) | (256 + 10)]),
        a("v_min_u32", Some(V(10)), &[V(11), V(10)]),
        a("v_readlane_b32", Some(S(15)), &[V(10), Code(128)]),
        a("v_min_u32", Some(V(10)), &[S(15), V(10)]),
        a("s_mov_b64", Some(S(126)), &[S(50)]),
        a("v_readlane_b32", Some(S(15)), &[V(10), Code(128 + 63)]),
        a("s_cmp_eq_i32", None, &[S(15), Code(193)]),
        Br(0x05, "done"), // s_cbranch_scc1
        a("v_cmpx_eq_u32", None, &[S(15), V(1)]),
        a("v_mov_b32", Some(V(2)), &[S(15)]),
        a("v_add_nc_u32", Some(V(2)), &[Code(135), V(2)]),
        a("s_andn2_wrexec_b64", Some(S(50)), &[S(50)]),
        Br(0x05, "mixed"), // s_cbranch_scc1
        L("done"),
        a("s_mov_b64", Some(S(126)), &[S(12)]),
        L("merge"),
        I(vec![sopp(0x00, 0)]), // s_nop 0
        L("skip"),
        a("s_mov_b64", Some(S(126)), &[S(6)]),
        I(vec![sopp(0x0A, 0)]), // s_barrier
    ]
}

pub(super) fn all_equal_diamond_mesh(shift: u32, out: u64) -> Vec<u8> {
    let mut items = all_equal_diamond(shift, 100, &[]);
    items.push(Item::I(store_by_lane(4, 2, out)));
    words_to_bytes(&link(&items))
}

pub(super) fn all_equal_diamond_opts() -> ShaderOptions {
    ShaderOptions { vgprs: 16, user_sgpr_count: 4, ..mesh_opts(128) }
}

#[test]
fn paired_uniform_w64_plan_all_equal_diamond_matches_the_interpreter() {
    for shift in [6, 5, 4] {
        let code = all_equal_diamond_mesh(shift, OUT);
        let want = console_lanes(&code, true, 128, &[], &[2]).remove(0);
        let expected: Vec<u32> = (0..128u32).map(|lid| if lid < 100 { (lid >> shift) + 7 } else { 0 }).collect();
        assert_eq!(want, expected, "interpreter, shift {shift}");
        let got = simt_lanes(&translate_gfx10_to_spirv(&code, &all_equal_diamond_opts()).unwrap().words, 128, OUT);
        assert_eq!(got, want, "planned SPIR-V against the interpreter, shift {shift}");
    }
}

#[test]
fn paired_mesh_observes_both_halves_at_branches_and_loop_exits() {
    use Item::{Br, I, L};
    let opts = ShaderOptions { user_sgpr_count: 4, ..mesh_opts(128) };
    let compare = |name: &str, program: &[Item]| {
        let code = words_to_bytes(&[v_mov(2, 0), link(program)].concat());
        let shader = checked(&code, &opts);
        agrees(&code, &shader.words, true, 128, &[], &[2], name);
    };
    let output = || I([vec![sopp(0x0A, 0)], store_by_lane(4, 2, OUT)].concat());
    let all = || I(vec![sop1(4, 126, 193)]);
    compare("any lane", &[
        I(vec![vopc(0xC1, 168, 0), sop2(0x0F, 8, 106, 126)]),
        Br(0x04, "done"), I(vec![vop1(1, 2, 129)]), L("done"), output(),
    ]);
    compare("write before restoring exec", &[
        I(vec![sop1(4, 12, 126), sop1(3, 14, 168)]), L("next"),
        I(vec![sop1(4, 126, 12), vopc(0xC1, 14, 0), sop2(0x0F, 12, 12, 106)]),
        Br(4, "exit"), I(vec![vop1(1, 2, 129), sop1(3, 14, 193)]), Br(2, "next"),
        L("exit"), all(), output(),
    ]);
    compare("nested break", &[
        I(vec![sop1(3, 14, 128), vopc(0xC1, 160, 0), sop1(4, 12, 106)]), L("loop"),
        I(vec![vop2(0x25, 2, 129, 2), sop2(0x0F, 12, 12, 12)]), Br(5, "next"),
        I(vec![sopc(6, 14, 128)]), Br(5, "exit"), L("next"),
        I(vec![sop2(0, 14, 14, 129), sopc(0x0A, 14, 131)]), Br(5, "loop"), L("exit"), output(),
    ]);
    compare("first half inactive on entry", &[
        I(vec![sop1(4, 8, 126), vopc(0x91, 159, 0)]), L("loop"),
        I(vec![vop1(2, 10, 256), vopc(0xD2, 10, 0), vop1(1, 2, 10), sop1(0x3A, 8, 8)]),
        Br(5, "loop"), all(), output(),
    ]);
    compare("previous iteration's scalar", &[
        I(vec![sop1(3, 11, 128), sop1(4, 8, 126)]), L("loop"),
        I(vec![vop2(0x25, 2, 11, 2), vop1(2, 10, 256), vopc(0xD2, 10, 0),
            sop1(3, 11, 10), sop1(0x3A, 8, 8)]), Br(5, "loop"), all(), output(),
    ]);
    compare("first lane's accumulator", &[
        I(vec![vop1(6, 1, 256), 0xD52B_0001, (0xF4 << 9) | 0xF2, vop1(2, 10, 257), vop1(1, 2, 10)]),
        output(),
    ]);
    compare("zero ballot", &[
        I(vec![vopc(0xC4, 132, 0), sop2(0x0F, 126, 126, 251), vop1(1, 2, 129)]),
        all(), output(),
    ]);
}

/// - If A (`v0 < 40`: wave 0 lanes 0..39 across both halves, wave 1 none, so wave 1 skips it):
///   a 64-lane ballot read by `s_bcnt1_i32_b64` (s10 = 34), a `v_readfirstlane_b32` of
///   `v0 + 100` (s11 = 100) and `v5 = 1` on active lanes;
/// - If B (`v0 < 100`: wave 0 all 64 lanes, wave 1 lanes 0..35): a scalar loop of `2 + 2 * wave`
///   turns (wave 0: 2, wave 1: 4) whose every turn ballots `s12 < lane` and adds its
///   `s_bcnt1_i32_b64` to s14 (wave 0: 63 + 62 = 125; wave 1: 35 + 34 + 33 + 32 = 134).
///
/// Each invocation stores `(s10 << 24) | (s11 << 16) | (v5 << 15) | s14` at `s[0:1] + 4 * v0`.
/// `nested`: If B's ballot loop runs inside a second, outer loop of two turns.
pub(super) fn s44b_hoisted_execz_mesh_words_with(nested: bool) -> Vec<u32> {
    use Item::{Br, I, L};
    let a = |name: &str, dst: Option<Arg>, src: &[Arg]| I(asm(name, dst, src));
    let (s, v, c) = (Arg::S, Arg::V, Arg::Code);
    let int = |n: u16| Arg::Code(128 + n);
    const EXECZ: u32 = 0x08;
    const SCC1: u32 = 0x05;
    let mut items = vec![
        a("s_mov_b32", Some(s(10)), &[int(7)]),
        a("s_mov_b32", Some(s(11)), &[int(9)]),
        a("v_mov_b32", Some(v(5)), &[int(0)]),
        a("v_add_nc_u32", Some(v(2)), &[Arg::Lit(100), v(0)]),
        a("v_cmpx_gt_u32", None, &[int(40), v(0)]),
        Br(EXECZ, "end_a"),
        a("v_cmp_lt_u32", None, &[int(5), v(0)]),
        a("s_bcnt1_i32_b64", Some(s(10)), &[s(106)]),
        a("v_readfirstlane_b32", Some(s(11)), &[v(2)]),
        a("v_mov_b32", Some(v(5)), &[int(1)]),
        L("end_a"),
        a("s_mov_b64", Some(s(126)), &[c(0xC1)]),
        // Loop bound 2 + 2 * wave (wave from s3 bits 24+).
        a("v_and_b32", Some(v(3)), &[int(63), v(0)]),
        a("s_mov_b32", Some(s(14)), &[int(0)]),
        a("s_mov_b32", Some(s(12)), &[int(0)]),
        a("s_lshr_b32", Some(s(4)), &[s(3), int(24)]),
        a("s_lshl_b32", Some(s(15)), &[s(4), int(1)]),
        a("s_add_u32", Some(s(15)), &[s(15), int(2)]),
        a("v_cmpx_gt_u32", None, &[Arg::Lit(100), v(0)]),
        Br(EXECZ, "end_b"),
        L("loop"),
        a("v_cmp_lt_u32", None, &[s(12), v(3)]),
        a("s_bcnt1_i32_b64", Some(s(13)), &[s(106)]),
        a("s_add_u32", Some(s(14)), &[s(14), s(13)]),
        a("s_add_u32", Some(s(12)), &[s(12), int(1)]),
        a("s_cmp_lt_u32", None, &[s(12), s(15)]),
        Br(SCC1, "loop"),
        L("end_b"),
        a("s_mov_b64", Some(s(126)), &[c(0xC1)]),
        // v4 = (s10 << 24) | (s11 << 16) | (v5 << 15) | s14
        a("v_mov_b32", Some(v(6)), &[s(10)]),
        a("v_lshlrev_b32", Some(v(6)), &[int(24), v(6)]),
        a("v_mov_b32", Some(v(7)), &[s(11)]),
        a("v_lshlrev_b32", Some(v(7)), &[int(16), v(7)]),
        a("v_or_b32", Some(v(6)), &[v(7), v(6)]),
        a("v_lshlrev_b32", Some(v(8)), &[int(15), v(5)]),
        a("v_or_b32", Some(v(6)), &[v(8), v(6)]),
        a("v_or_b32", Some(v(4)), &[s(14), v(6)]),
        // global_store_dword v[10:11], v4, off with v[10:11] = s[0:1] + 4 * v0
        a("v_lshlrev_b32", Some(v(9)), &[int(2), v(0)]),
        a("v_add_nc_u32", Some(v(10)), &[s(0), v(9)]),
        a("v_mov_b32", Some(v(11)), &[s(1)]),
        I(vec![0xDC70_8000, 0x007D_040A]),
    ];
    if nested {
        let at_loop = items.iter().position(|it| matches!(it, L("loop"))).unwrap();
        let outer = vec![
            a("s_mov_b32", Some(s(16)), &[int(0)]),
            L("outer"),
            a("s_mov_b32", Some(s(12)), &[int(0)]),
        ];
        items.splice(at_loop..at_loop, outer);
        let at_end = items.iter().position(|it| matches!(it, L("end_b"))).unwrap();
        let close = vec![
            a("s_add_u32", Some(s(16)), &[s(16), int(1)]),
            a("s_cmp_lt_u32", None, &[s(16), int(2)]),
            Br(SCC1, "outer"),
        ];
        items.splice(at_end..at_end, close);
    }
    link(&items)
}

#[test]
fn paired_uniform_w64_mesh_with_a_barrier_in_an_execz_arm_validates() {
    let words = s44b_hoisted_execz_mesh_words_with(false);
    let opts = ShaderOptions { vgprs: 16, user_sgpr_count: 2, ..mesh_opts(128) };

    // An `s_barrier` inside the execz arm cannot be hoisted: the state machine stays.
    let at_mov = words.iter().position(|&w| w == asm("v_mov_b32", Some(Arg::V(5)), &[Arg::Code(129)])[0]).unwrap();
    let mut with_barrier = words;
    with_barrier.insert(at_mov, sopp(0x0A, 0));
    let at_execz = with_barrier.iter().position(|&w| w >> 16 == 0xBF88).unwrap();
    with_barrier[at_execz] += 1;
    checked(&words_to_bytes(&with_barrier), &opts);
}

#[test]
fn paired_masked_w64_compute_exits_coop_and_validates() {
    use Item::{Br, I, L};
    let items = [
        I(asm("v_cmpx_gt_u32", None, &[Arg::Lit(48), Arg::V(0)])),
        Br(0x08, "exit"), // s_cbranch_execz
        I(asm("s_mov_b64", Some(Arg::S(6)), &[Arg::S(126)])),
        I(asm("v_cmpx_lt_u32", None, &[Arg::V(0), Arg::Lit(24)])),
        Br(0x08, "skip_inner"),
        I(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::V(0), Arg::Code(129)])),
        L("skip_inner"),
        I(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::S(6)])),
        I(asm("v_readfirstlane_b32", Some(Arg::S(8)), &[Arg::V(1)])),
        I(vec![sopp(0x0A, 0)]), // s_barrier
        I(asm("v_cmpx_gt_u32", None, &[Arg::Lit(32), Arg::V(0)])),
        Br(0x08, "exit"),
        I(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::S(8), Arg::V(0)])),
        L("exit"),
    ];
    let code = words_to_bytes(&link(&items));
    for wg_x in [64u32, 128, 1024] {
        checked(&code, &ShaderOptions { workgroup_size: [wg_x, 1, 1], target: paired_target(), ..ShaderOptions::default() });
    }
}

#[test]
fn paired_masked_w64_compute_all_equal_diamond_and_p94k_write_guard() {
    use Item::{Br, I, L};
    let build_compute_diamond = |extra: &[u32]| {
        let mut items = vec![I(asm("v_cmpx_gt_u32", None, &[Arg::Lit(96), Arg::V(0)])), Br(0x08, "exit")];
        items.extend(all_equal_diamond(5, 80, extra));
        items.push(L("exit"));
        words_to_bytes(&link(&items))
    };
    let opts = ShaderOptions { vgprs: 16, user_sgpr_count: 4, workgroup_size: [128, 1, 1], target: paired_target(), ..ShaderOptions::default() };

    // Read-only AllEqual arm: the diamond runs in w64_local_half (only the top-level early-exit
    // v_cmpx outside the diamond calls w64_pair_sync).
    checked(&build_compute_diamond(&[]), &opts);

    // Placing `image_store` or LDS atomic `ds_add_u32` inside the AllEqual scalar arm
    // must be refused by `writes_any_memory`, forcing the diamond out of `w64_local_half` onto
    // full cross-half Wave64 (`w64_pair_sync` calls strictly greater than clean).
    for extra in [[0xF020_0F08u32, 0x0002_0004], [0xD800_0000, 2 | (3 << 8)]] {
        checked(&build_compute_diamond(&extra), &ShaderOptions { strip_custom_ext_for_validation: true, ..opts.clone() });
    }
}

#[test]
fn paired_masked_w64_compute_refuses_unsafe_barriers_and_guards() {
    use Item::{Br, I, L};
    let barrier = || I(vec![sopp(0x0A, 0)]);
    let cmpx = |n: u32| I(asm("v_cmpx_gt_u32", None, &[Arg::Lit(n), Arg::V(0)]));
    // A divergent `If` holding an `s_barrier` before a top-level `s_barrier` stays on `coop_state_machine`.
    let pre_nested = [cmpx(48), Br(0x08, "after"), barrier(), L("after"), barrier()];
    // A top-level `s_barrier` followed by a nested `If` holding one in `post_tail` is refused, so no
    // non-uniform barrier can leak into `post_tail` after `if (exited) return;`.
    let post_nested = [
        cmpx(96),
        Br(0x08, "exit"),
        barrier(),
        cmpx(32),
        Br(0x08, "join"),
        barrier(),
        L("join"),
        I(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::Code(129)])),
        L("exit"),
    ];
    let opts = ShaderOptions { workgroup_size: [128, 1, 1], target: paired_target(), ..ShaderOptions::default() };
    for items in [&pre_nested[..], &post_nested] {
        checked(&words_to_bytes(&link(items)), &opts);
    }
    // v_cmpx_gt_u32 exec, 8, v0; s_cbranch_execz +1 over the s_barrier, beside explicit LDS.
    checked(&words_to_bytes(&[0x7DA8_0088, 0xBF88_0001, 0xBF8A_0000, S_ENDPGM]), &ShaderOptions { lds_bytes: 32 * 1024, ..opts });
}

fn fma_before_ballot(stage: ShaderStage) -> (Vec<u8>, ShaderOptions) {
    use Arg::{Code, S, V};
    // Full-EXEC arm so v_fma_f32 joins fused_group and v_cmp_lt_u32 (which does not read v3)
    // reaches coop_yield / w64_hoist_yield with the group still open.
    let mut arm = asm("v_fma_f32", Some(V(3)), &[V(0), V(1), V(2)]);
    arm.extend(asm("v_cmp_lt_u32", None, &[Code(128 + 5), V(0)]));
    arm.extend(asm("s_bcnt1_i32_b64", Some(S(10)), &[S(106)]));
    let mut words = asm("s_cmp_eq_u32", None, &[S(0), Code(129)]);
    words.push(0xBF85_0000 | arm.len() as u32); // s_cbranch_scc1
    words.extend(arm);
    if stage == ShaderStage::Compute {
        // Divergent s_barrier after the arm forces cooperative dispatch while keeping EXEC full above.
        words.extend(asm("v_cmpx_gt_u32", None, &[Code(128 + 40), V(0)]));
        words.push(0xBF88_0001); // s_cbranch_execz +1
        words.push(0xBF8A_0000); // s_barrier
        words.extend(asm("s_mov_b64", Some(S(126)), &[Code(0xC1)]));
    }
    words.extend(asm("v_add_f32", Some(V(0)), &[S(10), V(3)]));
    words.push(S_ENDPGM);
    let opts = ShaderOptions {
        stage,
        workgroup_size: [128, 1, 1],
        target: Target {
            wave64: Wave64::Paired,
            ..super::denormals::nvidia()
        },
        ..ShaderOptions::default()
    };
    (words_to_bytes(&words), opts)
}

#[test]
fn grouped_fma_before_a_cooperative_or_hoisted_ballot_validates() {
    for stage in [ShaderStage::Compute, ShaderStage::Mesh] {
        let (code, opts) = fma_before_ballot(stage);
        checked(&code, &opts);
    }
}

#[test]
fn a_deferred_v_readfirstlane_into_scalar_code_134_leaves_s6() {
    // v_readfirstlane_b32 into scalar code 134 after the barrier of one arm, which a uniform-if
    // plan defers to the merge; masked to 7 bits it would land on s6, the EXEC saved before the if.
    let rfl_134 = 0x7E00_0000u32 | 134 << 17 | 0x02 << 9 | 256;
    let mut then_arm = Vec::new();
    then_arm.extend(asm("v_mov_b32", Some(Arg::V(2)), &[Arg::Code(129)]));
    then_arm.push(sopp(0x0A, 0));
    then_arm.push(rfl_134);
    let mut else_arm = Vec::new();
    else_arm.extend(asm("v_mov_b32", Some(Arg::V(2)), &[Arg::Code(130)]));
    else_arm.push(sopp(0x0A, 0));
    let mut words = Vec::new();
    words.extend(asm("s_mov_b64", Some(Arg::S(6)), &[Arg::S(126)]));
    words.extend(asm("s_cmp_eq_u32", None, &[Arg::S(0), Arg::Code(129)]));
    words.push(sopp(0x05, (then_arm.len() + 1) as i16)); // s_cbranch_scc1 else
    words.extend(&then_arm);
    words.push(sopp(0x02, else_arm.len() as i16)); // s_branch merge
    words.extend(&else_arm);
    words.extend(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::S(6)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(2)), &[Arg::S(6)]));
    words.extend(store_by_lane(4, 2, OUT));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    let want = console_lanes(&code, true, 128, &[], &[2]).remove(0);
    assert_eq!(want, vec![u32::MAX; 128], "interpreter");
    let got = simt_lanes(&translate_gfx10_to_spirv(&code, &all_equal_diamond_opts()).unwrap().words, 128, OUT);
    assert_eq!(got, want, "planned SPIR-V against the interpreter");
}

#[test]
fn paired_region_ballot_cache_separates_local_and_full_consumers() {
    // Inside one divergent lane region, two ballots share the same SSA predicate (`const_bool(true)`
    // from `v_cmp_t_u32`): `s[10:11]` is consumed only locally by `v_cndmask_b32` (`is_local = true`,
    // zeroing the other half), while `vcc` (`s[106:107]`) is read after the region as full-wave
    // data (`is_local = false`). Because `s10 < s106` in `region_pending`, caching ballots by
    // `pred_val` alone let `vcc` reuse the half-local mask and zero the peer half's bits.
    let mut words = Vec::new();
    // Active lanes 0..48 so both halves of wave 0 (lo: 0..31, hi: 32..47) have set bits.
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Lit(48), Arg::V(0)]));
    // 1. Local-only ballot on `s[10:11]` with `pred_val = const_bool(true)` (VOP3 `v_cmp_t_u32` = 0x0C7).
    words.push(0xD4C7_000A);
    words.push((256 << 9) | 256);
    // 2. Local consumer of `s[10:11]` inside the same region.
    words.push(0xD501_0003); // v_cndmask_b32 v3, v1, v2, s[10:11]
    words.push((10 << 18) | (258 << 9) | 257);
    // 3. Full-wave ballot on `vcc` (`s[106:107]`) with the same `pred_val = const_bool(true)`.
    words.push(0xD4C7_006A);
    words.push((256 << 9) | 256);
    // 4. Full-wave data reads of `vcc_lo` / `vcc_hi` after the region closes.
    words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(106)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(5)), &[Arg::S(107)]));
    // Store `(v4, v5)` for lane `v0` at `OUT + v0 * 8`.
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(6)), &[Arg::Code(131), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(6)), &[Arg::Lit(OUT as u32), Arg::V(6)]));
    words.extend(v_mov(7, (OUT >> 32) as u32));
    words.extend([0xDC70_8000, 0x007D_0406]); // global_store_dword v[6:7], v4, off
    words.extend(asm("v_add_nc_u32", Some(Arg::V(6)), &[Arg::Code(132), Arg::V(6)]));
    words.extend([0xDC70_8000, 0x007D_0506]); // global_store_dword v[6:7], v5, off
    words.push(S_ENDPGM);

    let code = words_to_bytes(&words);
    let opts = ShaderOptions { workgroup_size: [128, 1, 1], vgprs: 8, target: paired_target(), ..ShaderOptions::default() };
    let compiled = checked(&code, &opts);

    let mut mem = HashMap::new();
    simt::run_workgroup(&compiled.words, 128, &mut mem);
    // Lane 0 (low half) must observe both halves of the full wave0 ballot (`0..48`).
    assert_eq!(mem[&OUT], 0xFFFF_FFFF, "lane 0 vcc_lo");
    assert_eq!(mem[&(OUT + 4)], 0x0000_FFFF, "lane 0 vcc_hi (peer half must not be zeroed)");
    // Lane 32 (high half) must likewise observe both halves of wave0.
    assert_eq!(mem[&(OUT + 32 * 8)], 0xFFFF_FFFF, "lane 32 vcc_lo (peer half must not be zeroed)");
    assert_eq!(mem[&(OUT + 32 * 8 + 4)], 0x0000_FFFF, "lane 32 vcc_hi");
}

#[test]
fn paired_coop_region_breaks_before_ds_append_and_validates() {
    // `ds_append` is excluded from LDS hazard tracking (`needs_lds_sync == false`) yet calls
    // `w64_ds_append_consume` -> `coop_yield` when paired cooperative yields split blocks.
    // `plan_region` must stop before `ds_append` so an in-region SSA `pred_val` is never live
    // across a cooperative switch-case split.
    let ds_append_v6 = [0xD800_0000u32 | (0x03E << 18), 6 << 24];
    let words = [
        0x7DA8_0088, // 0: v_cmpx_gt_u32 exec, 8, v0 (partial EXEC)
        0x7D88_0084, // 1: v_cmp_gt_u32 vcc, 4, v0 (nonconstant deferred ballot in region)
        ds_append_v6[0],
        ds_append_v6[1], // 2: ds_append v6 (must break region!)
        0xBF88_0001, // 3: s_cbranch_execz +1 -> skip s_barrier (non-uniform barrier -> coop_mode)
        0xBF8A_0000, // 4: s_barrier
        S_ENDPGM,
    ];
    let opts = ShaderOptions { dispatch_threads: true, workgroup_size: [128, 1, 1], lds_bytes: 256, vgprs: 8, target: paired_target(), ..ShaderOptions::default() };
    checked(&words_to_bytes(&words), &opts);
}

#[test]
fn single_wave_paired_w64_batches_consecutive_readfirstlanes_and_matches_interpreter() {
    let rfl = |s: u8, v: u8| asm("v_readfirstlane_b32", Some(Arg::S(s)), &[Arg::V(v)]);
    let add = |v: u8, k: u32| asm("v_add_nc_u32", Some(Arg::V(v)), &[Arg::V(0), Arg::Lit(k)]);
    let cmpx_ge = |k: u32| asm("v_cmpx_ge_u32", None, &[Arg::V(0), Arg::Lit(k)]);
    // Every lane on, then v5 = s8 with the other SGPRs' low bytes above it, stored by lane.
    let pack = |others: &[u8]| {
        let mut w = asm("s_mov_b64", Some(Arg::S(126)), &[Arg::Code(193)]);
        for (k, &s) in others.iter().enumerate() {
            let t = 12 + k as u8;
            w.extend(asm("s_lshl_b32", Some(Arg::S(t)), &[Arg::S(s), Arg::Code(128 + 8 * (k as u16 + 1))]));
            w.extend(asm("s_or_b32", Some(Arg::S(12)), &[Arg::S(12), Arg::S(if k == 0 { 8 } else { t })]));
        }
        w.extend(asm("v_mov_b32", Some(Arg::V(5)), &[Arg::S(12)]));
        w.extend(store_by_lane(6, 5, OUT));
        w.push(S_ENDPGM);
        w
    };
    let batch = |min_lane: u32, with_lds_and_shared: bool| {
        let mut w = [add(1, 10), add(2, 20), add(3, 30), add(4, 40)].concat();
        if with_lds_and_shared {
            // Touch one shared VGPR (`v8` when `opts.vgprs == 8`) and one DS op (`cfg.uses_lds`).
            w.extend(asm("v_mov_b32", Some(Arg::V(8)), &[Arg::V(1)]));
            w.extend([0xD800_0000u32 | (0x0D << 18), (1 << 8)]); // ds_write_b32 v0, v1
        }
        // EXEC narrowed to `lanes >= min_lane`, then 4 cross-half v_readfirstlane_b32 around an s_waitcnt 0: 1 barrier.
        w.extend([cmpx_ge(min_lane), rfl(8, 1), rfl(9, 2), vec![0xBF8C_0000], rfl(10, 3), rfl(11, 4), pack(&[9, 10, 11])].concat());
        words_to_bytes(&w)
    };
    let opts = ShaderOptions { vgprs: 8, target: paired_target(), ..ShaderOptions::default() };
    let agrees = |code: &[u8], threads: usize, what: &str| {
        let words = checked(code, &ShaderOptions { workgroup_size: [threads as u32, 1, 1], ..opts.clone() }).words;
        assert_eq!(simt_lanes(&words, threads, OUT), console_lanes(code, true, threads, &[], &[5])[0], "{what}");
    };

    // One wave with the high half (35), both halves' low lanes (5) and no lane (100) on, then two waves.
    for min_lane in [35, 5, 100] {
        agrees(&batch(min_lane, false), 64, &format!("min_lane={min_lane}"));
    }
    agrees(&batch(35, false), 128, "128-thread multi-wave run");

    // Flush hazards: a duplicate destination, a pending SGPR read by `v_readfirstlane_b32` and by
    // SALU mid-run, and a `v_cmpx` EXEC change between consecutive `v_readfirstlane_b32`s.
    let flush = [
        add(1, 10),
        add(2, 20),
        add(3, 30),
        cmpx_ge(35),
        rfl(8, 1),
        rfl(8, 2),
        asm("v_readfirstlane_b32", Some(Arg::S(9)), &[Arg::S(8)]),
        cmpx_ge(40),
        rfl(10, 3),
        asm("s_add_u32", Some(Arg::S(11)), &[Arg::S(10), Arg::Code(129)]),
        pack(&[9, 11]),
    ];
    agrees(&words_to_bytes(&flush.concat()), 64, "dup-dst / pending-src / v_cmpx flush");

    // LDS stride budget: implicit-max LDS stays at stride 1, and 48,992 B explicit LDS + 4 B sink
    // + 128 B shared VGPR (v8) + 16 B ballot + 8 B scalar = 49,148 B stays under the 49,152 B cap.
    let mut capped = opts.clone();
    capped.target.lds_limits.compute = 49_152;
    for lds_bytes in [0, 48_992] {
        checked(&batch(35, true), &ShaderOptions { lds_bytes, ..capped.clone() });
    }
}

#[test]
fn branchless_lane_region_defers_selects_and_preserves_inactive_lanes() {
    let mut words = Vec::new();
    // Seed sentinel values in v3 (untouched until v_swap_b32), v4, v5, v6, v7 across all 32 lanes.
    words.extend(v_mov(3, 0x5555_0000));
    words.extend(v_mov(4, 0x1111_0000));
    words.extend(v_mov(5, 0x2222_0000));
    words.extend(v_mov(6, 0x3333_0000));
    words.extend(v_mov(7, 0x4444_0000));
    // Activate lanes 0..16 only (lanes 16..31 inactive).
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Lit(16), Arg::V(0)]));
    // 7-write VALU region (> old MAX_MASKED_WRITES=4) exercising:
    // - repeated writes to v4 (1 deferred select instead of 3),
    // - v_cmp reading speculatively written v4 + v_cndmask into v6 + observed VCC mask,
    // - dead scratch v7 overwritten unconditionally after EXEC restore,
    // - v_swap_b32 swapping v4 with otherwise-unwritten v3 (isolating second-operand tracking).
    words.extend(asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(10), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(20), Arg::V(4)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(30), Arg::V(4)]));
    words.extend(asm("v_cmp_lt_u32", None, &[Arg::Lit(65), Arg::V(4)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(6)), &[Arg::Code(135), Arg::V(4), Arg::Code(106)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(7)), &[Arg::V(0), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(5)), &[Arg::Lit(100), Arg::V(7)]));
    words.extend(asm("v_swap_b32", Some(Arg::V(4)), &[Arg::V(3)]));
    // Restore full EXEC and kill v7 unconditionally; read VCC into v7 to observe EXEC masking.
    words.extend(s_mov(126, 0xFFFF_FFFF));
    words.extend(asm("v_mov_b32", Some(Arg::V(7)), &[Arg::S(106)]));
    // Store v3, v4, v5, v6, v7 (vcc_lo) per lane at OUT + lane * 32.
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(8)), &[Arg::Code(133), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(8)), &[Arg::Lit(OUT as u32), Arg::V(8)]));
    words.extend(v_mov(9, (OUT >> 32) as u32));
    for (idx, reg) in [3u32, 4, 5, 6, 7].into_iter().enumerate() {
        if idx > 0 {
            words.extend(asm("v_add_nc_u32", Some(Arg::V(8)), &[Arg::Code(132), Arg::V(8)]));
        }
        words.extend([0xDC70_8000, 0x007D_0008 | (reg << 8)]);
    }
    words.push(S_ENDPGM);

    let code = words_to_bytes(&words);
    let target = Target { nvidia_shapes: true, flushes_f32_denormals: false, ..Target::default() };
    let opts = ShaderOptions { vgprs: 10, target, ..super::single_wave32() };
    let compiled = checked(&code, &opts);
    let mut mem = HashMap::new();
    simt::run_workgroup(&compiled.words, 32, &mut mem);
    // Active lanes 6..16 have lane+60 > 65; inactive lanes 16..31 must NOT set VCC bits.
    let want_vcc: u32 = (6..16).fold(0u32, |m, l| m | (1u32 << l));
    for lane in 0..32u32 {
        let got: [u32; 5] = std::array::from_fn(|k| mem[&(OUT + u64::from(lane) * 32 + 4 * k as u64)]);
        assert_eq!(got[4], want_vcc, "lane {lane} observed VCC must mask out inactive lanes");
        let sum = lane + 60;
        // Active lanes: v4 (the sum) and v3 swapped by v_swap_b32. Inactive ones keep the pre-region values.
        let want = if lane < 16 { [sum, 0x5555_0000, 100 + lane * 2, if sum > 65 { sum } else { 7 }] } else { [0x5555_0000, 0x1111_0000, 0x2222_0000, 0x3333_0000] };
        assert_eq!(got[..4], want, "lane {lane}: v3, v4, v5, v6");
    }

    // Also verify `fused_grouping = true` inside a branchless region with LIVE results stored out:
    // two independent `v_fma_f32` writes under partial EXEC must share one fused-group selection merge.
    let mut fma_words = Vec::new();
    fma_words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Lit(16), Arg::V(0)]));
    fma_words.extend(asm("v_fma_f32", Some(Arg::V(4)), &[Arg::V(1), Arg::V(2), Arg::V(3)]));
    fma_words.extend(asm("v_fma_f32", Some(Arg::V(5)), &[Arg::V(2), Arg::V(3), Arg::V(1)]));
    fma_words.extend(s_mov(126, 0xFFFF_FFFF));
    fma_words.extend(address(8, OUT));
    fma_words.extend([0xDC70_8000, 0x007D_0408]);
    fma_words.extend([0xDC70_8000, 0x007D_0508]);
    fma_words.push(S_ENDPGM);
    checked(&words_to_bytes(&fma_words), &opts);
}

#[test]
fn branchless_lane_region_rejects_hoisted_ds_swizzle_and_preserves_inactive_lanes() {
    // `ds_swizzle_b32` between two lane VALU ops is placed in `plan.hoisted` by `plan_region`.
    // The branchless path must bail out so `v5` is not overwritten on inactive lanes.
    // ds_swizzle_b32 v5, v0 offset:0x8000 (DS opcode 0x35, vd=5, addr=v0 -> qdmode lane 0 = lane & !3)
    let ds_swizzle_v5_v0 = [0xD800_8000u32 | (0x35 << 18), 5 << 24];
    let mut words = Vec::new();
    words.extend(v_mov(4, 0x1111_0000));
    words.extend(v_mov(5, 0x5555_5555));
    words.extend(v_mov(6, 0x6666_0000));
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Lit(16), Arg::V(0)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::Code(129)])); // 1
    words.extend(ds_swizzle_v5_v0);
    words.extend(asm("v_mov_b32", Some(Arg::V(6)), &[Arg::Code(130)])); // 2
    words.extend(s_mov(126, 0xFFFF_FFFF));
    words.extend(store_by_lane(8, 5, OUT));
    words.push(S_ENDPGM);

    let opts = ShaderOptions { vgprs: 10, target: Target { nvidia_shapes: true, ..Target::default() }, ..super::single_wave32() };
    let got = simt_lanes(&checked(&words_to_bytes(&words), &opts).words, 32, OUT);
    // Active lanes take v5 from ds_swizzle_b32 offset:0x8000; the hoisted swizzle must not clobber inactive ones.
    let want: Vec<u32> = (0..32).map(|lane| if lane < 16 { lane & !3 } else { 0x5555_5555 }).collect();
    assert_eq!(got, want);
}

/// Under paired wave64 with cooperative yields (`dispatch_threads` and a non-uniform barrier) and
/// software f32 flushing, neither an open `fused_group` nor the deferred branchless path's
/// `saved_vals` crosses a `coop_yield` switch split (closing the group later would reference
/// pre-yield SSA IDs): after an unclamped `v_fma_mix_f32` (`opsel_hi = 001`) and an unrelated
/// `v_readlane_b32`, with live `v4`/`v5` beside a full-mask `v_cmp` read through `vcc_hi`, a
/// hoisted `ds_bpermute_b32` (an inactive-lane snapshot of `v4` would live across the yield), and
/// a hoisted `s_wqm_b64` (a ballot producer that yields via `coop_sync_1`).
#[test]
fn paired_coop_yields_carry_no_fused_group_or_branchless_lanes_across_a_split() {
    let mut target = paired_target();
    target.nvidia_shapes = true;
    target.flushes_f32_denormals = false;
    let opts = ShaderOptions { dispatch_threads: true, workgroup_size: [128, 1, 1], vgprs: 10, target, ..ShaderOptions::default() };
    let mix = assemble("v_fma_mix_f32", Some(Arg::V(4)), &[Arg::V(0), Arg::V(1), Arg::V(2)], Mods { opsel_hi: 0b001, ..Mods::default() }).unwrap();
    let readlane = vec![0xD500_0000 | (0x360 << 16) | 4, 261]; // v_readlane_b32 s4, v5, s0
    let cmpx = asm("v_cmpx_gt_u32", None, &[Arg::Lit(48), Arg::V(0)]);
    let fma = asm("v_fma_f32", Some(Arg::V(4)), &[Arg::V(1), Arg::V(2), Arg::V(3)]);
    let v4_lane = asm("v_mov_b32", Some(Arg::V(4)), &[Arg::V(0)]);
    let add = asm("v_add_nc_u32", Some(Arg::V(5)), &[Arg::V(0), Arg::Code(129)]);
    let all_on = asm("s_mov_b64", Some(Arg::S(126)), &[Arg::Code(193)]);
    let skipped_barrier = vec![0xBF88_0001, 0xBF8A_0000]; // s_cbranch_execz +1 over the s_barrier
    let ds_bpermute_v6_v0_v1 = vec![0xD800_0000 | (0xB3 << 18), (6 << 24) | (1 << 8)];
    let end = vec![S_ENDPGM];
    let programs = [
        vec![mix, readlane, cmpx.clone(), skipped_barrier.clone(), all_on.clone(), address(8, OUT), asm("v_mov_b32", Some(Arg::V(6)), &[Arg::S(4)]), global_store(8, 4, 0), global_store(8, 6, 4), end.clone()],
        vec![
            cmpx.clone(),
            fma.clone(),
            asm("v_cmp_gt_u32", None, &[Arg::V(0), Arg::Lit(8)]),
            add.clone(),
            asm("v_mov_b32", Some(Arg::V(6)), &[Arg::S(107)]),
            skipped_barrier.clone(),
            address(8, OUT),
            global_store(8, 4, 0),
            global_store(8, 5, 0),
            global_store(8, 6, 0),
            end.clone(),
        ],
        vec![v4_lane.clone(), cmpx.clone(), fma.clone(), ds_bpermute_v6_v0_v1, add, all_on.clone(), skipped_barrier.clone(), address(8, OUT), global_store(8, 4, 0), global_store(8, 5, 4), global_store(8, 6, 8), end.clone()],
        vec![
            v4_lane,
            cmpx,
            fma,
            asm("s_wqm_b64", Some(Arg::S(8)), &[Arg::S(126)]),
            asm("v_mov_b32", Some(Arg::V(5)), &[Arg::S(9)]),
            all_on,
            skipped_barrier,
            address(8, OUT),
            global_store(8, 4, 0),
            global_store(8, 5, 4),
            end,
        ],
    ];
    for words in programs {
        checked(&words_to_bytes(&words.concat()), &opts);
    }
}

#[test]
fn wave32_lane_bool_elides_ballots_salu_masks_and_carry_chains_under_exec_change() {
    // Under narrowed EXEC (`lane < 20`), build compound boolean masks via `v_cmp_*` + `s_and_b32`
    // + `s_andn2_b32(exec, ...)` + `v_cndmask_b32` after restoring full EXEC, plus a 64-bit
    // `v_add_co_u32` -> `v_add_co_ci_u32` carry chain. None of these masks are read as scalar
    // data or live at `s_endpgm`, so all of their ballots and inverse ballots must vanish under
    // `nvidia_shapes: true` while matching the GFX10 interpreter bit-for-bit.
    let mut words = Vec::new();
    // Narrow EXEC to lanes 0..20.
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 20), Arg::V(0)]));
    // s4 = (lane >= 4) & exec, s5 = (lane < 12) & exec -> s6 = s4 & s5 (4..12)
    words.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 4)]));
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(5)), &[Arg::V(0), Arg::Code(128 + 12)]));
    words.extend(asm("s_and_b32", Some(Arg::S(6)), &[Arg::S(4), Arg::S(5)]));
    // s7 = exec & !s6 (active lanes 0..4 and 12..20; inactive lanes 20..32 stay 0!)
    words.extend(asm("s_andn2_b32", Some(Arg::S(7)), &[Arg::S(126), Arg::S(6)]));
    // Restore full EXEC = -1 before consuming s6 and s7 via v_cndmask_b32.
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::Code(193)]));
    words.extend(v_mov(6, 200));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128 + 10), Arg::Code(128 + 20), Arg::S(6)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::Code(128 + 50), Arg::V(6), Arg::S(7)]));
    // 64-bit carry chain: (0xFFFF_FFE0 + lane) + 0x10 carries for lane >= 16.
    words.extend(asm("v_add_nc_u32", Some(Arg::V(3)), &[Arg::Lit(0xFFFF_FFE0), Arg::V(0)]));
    // VOP3 v_add_co_u32 v3, s8, v3, 16 (op=0x30F, vd=3, sdst=8, src0=v3(259), src1=144(16))
    words.extend([0xD70F_0803, (144 << 9) | 259]);
    // VOP3 v_add_co_ci_u32 v4, vcc_lo, 0, 5, s8 (op=0x128, vd=4, sdst=106, src0=128(0), src1=133(5), src2=8)
    words.extend([0xD528_6A04, (8 << 18) | (133 << 9) | 128]);
    // Pack v1 + v2 + (v4 << 16) and store at OUT + lane * 4.
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(4)), &[Arg::Code(128 + 16), Arg::V(4)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::V(1), Arg::V(2)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::V(1), Arg::V(4)]));
    words.extend(store_by_lane(8, 1, OUT));
    words.push(S_ENDPGM);

    let code = words_to_bytes(&words);
    let want = console_lanes(&code, false, 32, &[], &[1]).remove(0);
    let opts = ShaderOptions { vgprs: 10, ..super::single_wave32() };
    translate_gfx10_to_spirv(&code, &ShaderOptions { target: Target { gfx: crate::HostGfx::Gfx11, ..Target::default() }, ..opts.clone() }).unwrap();
    // Only the initial EXEC ballot + `v_cmpx_gt_u32` need ballots; all 4 lane-only masks vanish
    // on both `nvidia_shapes` and native GFX10.3.
    for nvidia_shapes in [false, true] {
        let words = checked(&code, &ShaderOptions { target: Target { nvidia_shapes, ..Target::default() }, ..opts.clone() }).words;
        assert_eq!(simt_lanes(&words, 32, OUT), want, "nvidia_shapes {nvidia_shapes}: the wave32 lane-bool chain against the GFX10 interpreter");
    }
}

#[test]
fn paired_intra_half_permute_swizzle_and_permlane_match_interpreter() {
    const EXEC_LO: u32 = 0x3355_0F0F;
    const EXEC_HI: u32 = !EXEC_LO;

    let mut words: Vec<u32> = Vec::new();
    // Save full EXEC and set distinct per-lane payloads + intra-half addresses whose bit 5
    // crosses halves if masked by 63 instead of GFX10.3's 31-lane per-half mask.
    words.extend(asm("s_mov_b64", Some(Arg::S(6)), &[Arg::S(126)]));
    words.extend(s_mov(8, 0x0123_4567));
    words.extend(s_mov(9, 0x89AB_CDEF));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(0x1000), Arg::V(0)]));
    // v2 = (v0 ^ 0x23) << 2  (ds_bpermute_b32 address with bit 5 flipped across halves)
    words.extend(asm("v_xor_b32", Some(Arg::V(2)), &[Arg::Lit(0x23), Arg::V(0)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(2)), &[Arg::Code(130), Arg::V(2)]));
    // v3 = ((v0 ^ 0x22) & 0x3E) << 2  (ds_permute_b32 address with collisions and bit 5 flipped)
    words.extend(asm("v_xor_b32", Some(Arg::V(3)), &[Arg::Lit(0x22), Arg::V(0)]));
    words.extend(asm("v_and_b32", Some(Arg::V(3)), &[Arg::Lit(0x3E), Arg::V(3)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(3)), &[Arg::Code(130), Arg::V(3)]));
    for dst in 6u8..=12 {
        words.extend(asm("v_or_b32", Some(Arg::V(dst)), &[Arg::Lit(0xDEAD_0000), Arg::V(0)]));
    }

    // Asymmetric divergent EXEC (`EXEC_HI == !EXEC_LO`) so reading `EXEC_LO` in lanes 32..63
    // flips every single active/inactive source decision in the upper half.
    words.extend(s_mov(126, EXEC_LO));
    words.extend(s_mov(127, EXEC_HI));

    // 0: ds_bpermute_b32 v6, v2, v1 offset:4
    words.extend([0xD800_0000 | (0x0B3 << 18) | 4, 2 | (1 << 8) | (6 << 24)]);
    // 1: ds_permute_b32 v7, v3, v1
    words.extend([0xD800_0000 | (0x0B2 << 18), 3 | (1 << 8) | (7 << 24)]);
    // 2: ds_swizzle_b32 v8, v1 offset:0x801B (quad reverse)
    words.extend([0xD800_0000 | (0x035 << 18) | 0x801B, 1 | (8 << 24)]);
    // 3: ds_swizzle_b32 v9, v1 offset:0x1C1F (bitmode lane ^ 7 within 32-lane half)
    words.extend([0xD800_0000 | (0x035 << 18) | 0x1C1F, 1 | (9 << 24)]);
    // 4: v_permlane16_b32 v10, v1, s8, s9 (fi=0, bound_ctrl=0 -> preserve v10 on inactive src)
    words.extend([0xD777_0000 | 10, (256 + 1) | (8 << 9) | (9 << 18)]);
    // 5: v_permlanex16_b32 v11, v1, s8, s9 bound_ctrl:1 (fi=0, bound_ctrl=1 -> 0 on inactive src)
    words.extend([0xD778_0000 | (2 << 11) | 11, (256 + 1) | (8 << 9) | (9 << 18)]);
    // 6: v_permlanex16_b32 v12, v1, s8, s9 fi:1 (fi=1 -> ignore EXEC on src)
    words.extend([0xD778_0000 | (1 << 11) | 12, (256 + 1) | (8 << 9) | (9 << 18)]);

    // Restore full EXEC and store v6..=v12 to consecutive 256-byte slots.
    words.extend(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::S(6)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(4)), &[Arg::Code(130), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(OUT as u32), Arg::V(4)]));
    words.extend(v_mov(5, (OUT >> 32) as u32));
    for (slot, reg) in (6u32..=12).enumerate() {
        let off = (slot as u32) * 0x100;
        words.extend([0xDC70_8000 | off, 0x007D_0000 | (reg << 8) | 4]);
    }
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);

    let want = console_lanes(&code, true, 64, &[], &[6, 7, 8, 9, 10, 11, 12]);

    let names = [
        "ds_bpermute_b32",
        "ds_permute_b32",
        "ds_swizzle_quad",
        "ds_swizzle_bitmode",
        "v_permlane16_preserve",
        "v_permlanex16_zero",
        "v_permlanex16_fi",
    ];
    for guarded in [false, true] {
        let target = Target { wave64: Wave64::Paired, guarded_lane_shuffle: guarded, ..Target::default() };
        let words = checked(&code, &ShaderOptions { vgprs: 16, user_sgpr_count: 4, target, ..ShaderOptions::default() }).words;
        for (slot, label) in names.iter().enumerate() {
            let got = simt_lanes(&words, 64, OUT + 0x100 * slot as u64);
            assert_eq!(got, want[slot], "{label} diverged from GFX10.3 interpreter (guarded={guarded})");
        }
    }
}

#[test]
fn wave32_divergent_region_omits_duplicate_ballot_and_promotes_lane_only_phi() {
    // Inside a wave32 divergent `exec region` (forced by a `global_load_dword` in the region),
    // test three masks:
    //  - `s4`: consumed only inside the region -> `LocalOnly` (0 ballots, 0 phi)
    //  - `s5`: consumed as lane-bit AFTER the region -> `RegionPhiOnly` (0 ballots, 1 bool phi)
    //  - `s6`: read as scalar data via `v_mov_b32` AFTER the region -> 1 converged ballot (not 2!)
    const IN_BUF: u64 = 0x1000_0000;
    let mut words = Vec::new();
    words.extend(address(8, IN_BUF));
    // Narrow EXEC to lanes 0..16.
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 16), Arg::V(0)]));
    // Divergent region: global_load_dword v1, v[8:9], off + three v_cmps + in-region v_cndmask.
    words.extend([0xDC30_8000, 0x017D_0008]); // global_load_dword v1, v[8:9], off
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 8)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::Code(129), Arg::Code(130), Arg::S(4)]));
    words.extend(asm("v_cmp_ge_u32", Some(Arg::S(5)), &[Arg::V(0), Arg::Code(128 + 6)]));
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(6)), &[Arg::V(0), Arg::Code(128 + 10)]));
    // Restore EXEC = -1 (breaks region -> merge_lbl).
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::Code(193)]));
    // Post-region lane-only read of s5 (inactive lanes 16..31 must observe false!).
    words.extend(asm("v_cndmask_b32", Some(Arg::V(3)), &[Arg::Code(128 + 10), Arg::Code(128 + 30), Arg::S(5)]));
    // Post-region scalar read of s6 (must observe 0x0000_03FF across all lanes!).
    words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(6)]));
    words.extend(store_regs(6, &[2, 3, 4]));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    let target = Target { gfx: crate::HostGfx::Gfx11, ..Target::default() };
    let opts = ShaderOptions { target, ..nvidia32(10) };
    translate_gfx10_to_spirv(&code, &opts).unwrap();
    // Base emits 2 ballots per v_cmp (1 in-region + 1 at merge = 6 ballots for s4/s5/s6).
    // With nvidia_shapes, s4 & s5 emit 0 ballots and s6 emits 1 converged ballot (-5 ballots!).
    let nv = checked(&code, &ShaderOptions { target: Target { nvidia_shapes: true, ..target }, ..opts });
    agrees(&code, &nv.words, false, 32, &[(IN_BUF, 0x1234_5678)], &[2, 3, 4], "v2, v3 (RegionPhiOnly), v4 (scalar s6)");
}

#[test]
fn salu_bool_preserves_live_scc_and_non_mask_scalar_reads() {
    // Case A: `s_and_b32 s6, s4, s5` whose SCC is consumed by `s_cselect_b32` must NOT be elided,
    // yet `v_cndmask_b32` still reads `s6` from `lane_bool_cache` with exact results.
    // Case B: `v_cndmask_b32 v2, vcc_lo, 55, vcc_lo` reads `vcc_lo` as scalar data (`src0`) AND
    // as a lane mask (`src2`) -> `vcc_lo` MUST stay `LiveScalar` (not elided!).
    let mut words = Vec::new();
    words.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 10)]));
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(5)), &[Arg::V(0), Arg::Code(128 + 20)]));
    words.extend(asm("s_and_b32", Some(Arg::S(6)), &[Arg::S(4), Arg::S(5)]));
    // Live SCC consumer!
    words.extend(asm("s_cselect_b32", Some(Arg::S(7)), &[Arg::Code(128 + 60), Arg::Code(128 + 33)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(129), Arg::Code(130), Arg::S(6)]));
    // Case B: vcc_lo = (lane < 5) -> 0x1F; used in BOTH src0 and src2 of v_cndmask_b32.
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(106)), &[Arg::V(0), Arg::Code(128 + 5)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::S(106), Arg::Code(128 + 55), Arg::S(106)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(3)), &[Arg::S(7)]));
    words.extend(store_regs(8, &[1, 2, 3]));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    agrees(&code, &checked(&code, &nvidia32(10)).words, false, 32, &[], &[1, 2, 3], "v1, v2, s_cselect");
}

#[test]
fn paired_wave64_lane_bool_elides_w64_ballots_across_dead_block_exit() {
    // Paired wave64 `[128, 1, 1]`: two `v_cmp_*` + `s_andn2_b64` + `v_cndmask_b32` followed by
    // an unconditional branch to an exit block where those SGPRs are dead. Inter-block SGPR
    // liveness + SALU boolean elision must eliminate the `w64_ballot` barriers while preserving
    // exact results across all 128 lanes (both 32-lane halves of both wave64s).
    let mut words = Vec::new();
    words.extend(v_mov(5, 80));
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Lit(100), Arg::V(0)]));
    words.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 20)]));
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(6)), &[Arg::V(0), Arg::V(5)]));
    words.extend(asm("s_and_b64", Some(Arg::S(8)), &[Arg::S(4), Arg::S(6)]));
    words.extend(asm("s_andn2_b64", Some(Arg::S(10)), &[Arg::S(126), Arg::S(8)]));
    words.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128 + 5), Arg::Code(128 + 9), Arg::S(10)]));
    words.push(0xBF82_0000); // s_branch +0 (splits into a second CFG basic block!)
    words.extend(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::Code(193)]));
    words.extend(store_by_lane(8, 1, OUT));
    words.push(S_ENDPGM);

    let code = words_to_bytes(&words);
    let opts = ShaderOptions { workgroup_size: [128, 1, 1], vgprs: 10, target: paired_target(), ..ShaderOptions::default() };
    translate_gfx10_to_spirv(&code, &opts).unwrap();
    let nv = checked(&code, &ShaderOptions { target: Target { nvidia_shapes: true, ..paired_target() }, ..opts });
    agrees(&code, &nv.words, true, 128, &[], &[1], "paired wave64 lane-bool");
}

#[test]
fn guarded_lane_shuffle_caches_active_subgroup_mask_per_block() {
    // Two consecutive `v_readlane_b32` ops in the same basic block with `guarded_lane_shuffle`
    // and `nvidia_shapes` must share one `OpGroupNonUniformBallot(true)` mask.
    let mut words = Vec::new();
    words.extend(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::V(0), Arg::Lit(10)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(3)), &[Arg::V(0), Arg::Lit(20)]));
    // VOP3 v_readlane_b32 s4, v2, 5 (op=0x360, sdst=4, src0=v2(258), src1=133(5))
    words.extend([0xD500_0000 | (0x360 << 16) | 4, (133 << 9) | 258]);
    // VOP3 v_readlane_b32 s5, v3, 7 (op=0x360, sdst=5, src0=v3(259), src1=135(7))
    words.extend([0xD500_0000 | (0x360 << 16) | 5, (135 << 9) | 259]);
    words.extend(asm("s_add_u32", Some(Arg::S(4)), &[Arg::S(4), Arg::S(5)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(4)]));
    words.extend(store_by_lane(8, 4, OUT));
    words.push(S_ENDPGM);

    let code = words_to_bytes(&words);
    let target = Target { gfx: crate::HostGfx::Gfx11, guarded_lane_shuffle: true, ..Target::default() };
    translate_gfx10_to_spirv(&code, &ShaderOptions { target, ..nvidia32(10) }).unwrap();
    let nv = checked(&code, &ShaderOptions { target: Target { nvidia_shapes: true, ..target }, ..nvidia32(10) });
    agrees(&code, &nv.words, false, 32, &[], &[4], "cached active-subgroup shuffle");
}

#[test]
fn divergent_region_scalar_read_and_v_div_fmas_match_interpreter() {
    // Regression for:
    // 1. In-region scalar reads (`v_mov_b32 v4, s6` and `v_mbcnt_lo_u32_b32 v5, s6, 0`) in wave32
    //    and native wave64 must split the region instead of observing a `0` placeholder.
    // 2. Implicit `VCC` read by `v_div_fmas_f32` after a divergent region must keep `VCC` live
    //    instead of dropping its merge ballot as `LocalOnly`.
    const IN_BUF: u64 = 0x1000_0000;

    // Case 1: in-region scalar read before EXEC restore.
    let mut words = Vec::new();
    words.extend(address(8, IN_BUF));
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 16), Arg::V(0)]));
    words.extend([0xDC30_8000, 0x017D_0008]); // global_load_dword v1, v[8:9], off
    words.extend(asm("v_cmp_lt_u32", Some(Arg::S(6)), &[Arg::V(0), Arg::Code(128 + 10)]));
    words.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(6)]));
    // VOP3 v_mbcnt_lo_u32_b32 v5, s6, 0 (op=0x365, vd=5, src0=s6(6), src1=128(0))
    words.extend([0xD400_0000 | (0x365 << 16) | 5, 6 | (128 << 9)]);
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::Code(193)]));
    words.extend(store_regs(6, &[4, 5]));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    agrees(&code, &checked(&code, &nvidia32(10)).words, false, 32, &[(IN_BUF, 0x1234_5678)], &[4, 5], "in-region scalar reads");
    // Native wave64 must also split before `v_mov_b32 v4, s6` when `defer_region_ballots` is set.
    checked(&code, &ShaderOptions { vgprs: 10, target: Target { wave64: Wave64::Native, nvidia_shapes: true, ..Target::default() }, ..ShaderOptions::default() });

    // Case 2: implicit VCC read by `v_div_fmas_f32` after a divergent region (wave32 + paired wave64).
    for (wave64, threads, target) in [
        (false, 32usize, Target { nvidia_shapes: true, ..Target::default() }),
        (true, 64usize, Target { nvidia_shapes: true, ..paired_target() }),
    ] {
        let mut w = Vec::new();
        w.extend(v_mov(1, 1.5_f32.to_bits()));
        w.extend(v_mov(2, 2.0_f32.to_bits()));
        w.extend(address(8, IN_BUF));
        w.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 16), Arg::V(0)]));
        w.extend([0xDC30_8000, 0x017D_0008]); // global_load_dword v1 -> forces divergent region
        w.extend(asm("v_cmp_lt_u32", Some(Arg::S(106)), &[Arg::V(0), Arg::Code(128 + 10)]));
        let exec_restore = if wave64 { "s_mov_b64" } else { "s_mov_b32" };
        w.extend(asm(exec_restore, Some(Arg::S(126)), &[Arg::Code(193)]));
        // VOP3 v_div_fmas_f32 v3, v2, v2, v2 (op=0x16F, vd=3, src0=v2(258), src1=v2(258), src2=v2(258))
        w.extend([0xD56F_0003, (258 << 18) | (258 << 9) | 258]);
        w.extend(store_by_lane(6, 3, OUT));
        w.push(S_ENDPGM);
        let bytes = words_to_bytes(&w);
        let opts = |nvidia_shapes| ShaderOptions { wave64, workgroup_size: [threads as u32, 1, 1], vgprs: 10, target: Target { nvidia_shapes, ..target }, ..ShaderOptions::default() };
        let run = |words: &[u32]| {
            let mut mem = HashMap::from([(IN_BUF, 1.0_f32.to_bits())]);
            simt::run_workgroup(words, threads, &mut mem);
            (0..threads as u64).map(|l| mem[&(OUT + 4 * l)]).collect::<Vec<u32>>()
        };
        let base = run(&translate_gfx10_to_spirv(&bytes, &opts(false)).unwrap().words);
        let got = run(&checked(&bytes, &opts(true)).words);
        let want: Vec<u32> = (0..threads).map(|l| if l < 10 { (6.0_f32 * 2.0_f32.powi(32)).to_bits() } else { 6.0_f32.to_bits() }).collect();
        assert_eq!(got, base, "v_div_fmas_f32 diverged from base (wave64={wave64})");
        assert_eq!(got, want, "v_div_fmas_f32 wrong VCC scaling (wave64={wave64})");
    }
}

#[test]
fn elided_v_cmp_under_narrowed_exec_masks_inactive_lanes_after_exec_widens() {
    // Regression pinning `eff_for_cache` in `write_lane_mask`: when an elided `v_cmp` executes
    // under narrowed EXEC (outside a divergent region), inactive lanes must read 0 from the
    // cached lane-bool even after EXEC widens before `v_cndmask_b32`.
    let mut words = Vec::new();
    words.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 20), Arg::V(0)])); // lanes 0..19 active
    words.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 4)])); // true on 4..31, masked to 4..19
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::Code(193)])); // exec_lo = -1
    words.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128), Arg::Code(129), Arg::S(4)]));
    words.extend(store_by_lane(6, 1, OUT));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    translate_gfx10_to_spirv(&code, &ShaderOptions { target: Target { gfx: crate::HostGfx::Gfx11, ..Target::default() }, ..nvidia32(8) }).unwrap();
    agrees(&code, &checked(&code, &nvidia32(8)).words, false, 32, &[], &[1], "elided v_cmp");
    let want: Vec<u32> = (0..32).map(|lane| u32::from((4..20).contains(&lane))).collect();
    assert_eq!(console_lanes(&code, false, 32, &[], &[1])[0], want);
}

#[test]
fn wrexec_sets_modifies_exec_and_preserves_exec_read_mask() {
    // Regression: `_wrexec_` implicitly writes EXEC; `cfg.modifies_exec` must see it so
    // `s_mov_b32 s4, exec_lo` does not elide to constant `true` in shaders with no other EXEC writers.
    let mut words = Vec::new();
    words.extend(asm("s_andn2_wrexec_b32", Some(Arg::S(8)), &[Arg::Code(193)])); // EXEC = (-1) & ~(-1) = 0
    words.extend(asm("s_mov_b32", Some(Arg::S(4)), &[Arg::S(126)])); // s4 = exec_lo (0)
    words.extend(asm("s_andn2_wrexec_b32", Some(Arg::S(9)), &[Arg::Code(193)])); // EXEC = (-1) & ~0 = -1
    words.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128), Arg::Code(129), Arg::S(4)]));
    words.extend(store_by_lane(6, 1, OUT));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);
    agrees(&code, &checked(&code, &nvidia32(8)).words, false, 32, &[], &[1], "s_andn2_wrexec_b32");
    assert_eq!(console_lanes(&code, false, 32, &[], &[1])[0], vec![0; 32], "every lane reads exec_lo == 0 after s_andn2_wrexec_b32");
}

#[test]
fn wave64_region_merge_cache_and_partial_half_writes_match_interpreter() {
    // Regression for:
    // 3. Wave64 region merges must not evict their own `lane_bool_cache` entry when writing the
    //    high half (`c + 1`), and in-place `cache_salu` chains must preserve upstream cache demand.
    // 4. Wave64 32-bit half-writes (`s_mov_b32 s4, 0`, `s_mov_b32 s7, 0`, overlapping `v_cmp s[9:10]`,
    //    and half-write after an SALU pair) must keep scalar storage live for the surviving half.
    const IN_BUF: u64 = 0x1000_0000;

    // Case A (Bug 3 + in-place cache_salu): divergent region defines s[4:5] (scalar-live) and
    // s[6:7] (RegionPhiOnly), followed by elided `s_and_b64 s[8:9], s[4:5], s[6:7]` and an
    // in-place `cache_salu` chain on `s[10:11]`.
    let mut w = Vec::new();
    w.extend(address(8, IN_BUF));
    w.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 48), Arg::V(0)]));
    w.extend([0xDC30_8000, 0x017D_0008]); // global_load_dword v1 -> forces divergent region
    w.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 12)]));
    w.extend(asm("v_cmp_lt_u32", Some(Arg::S(6)), &[Arg::V(0), Arg::Code(128 + 40)]));
    w.extend(asm("s_mov_b64", Some(Arg::S(126)), &[Arg::Code(193)]));
    w.extend(asm("s_and_b64", Some(Arg::S(8)), &[Arg::S(4), Arg::S(6)]));
    // In-place SALU chain (`s[10:11]`) consumed only via elided lane-bool ops so `s[6:7]` stays
    // `RegionPhiOnly` and `s[10:11]` exercises pure in-place `cache_salu` demand propagation.
    w.extend(asm("s_or_b64", Some(Arg::S(10)), &[Arg::S(4), Arg::S(6)]));
    w.extend(asm("s_and_b64", Some(Arg::S(10)), &[Arg::S(10), Arg::S(8)]));
    w.extend(asm("s_xor_b64", Some(Arg::S(12)), &[Arg::S(10), Arg::S(4)]));
    w.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::Code(128 + 10), Arg::Code(128 + 20), Arg::S(8)]));
    w.extend(asm("v_cndmask_b32", Some(Arg::V(3)), &[Arg::Code(128 + 30), Arg::Code(128 + 40), Arg::S(12)]));
    w.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(4)]));
    w.extend(store_regs(6, &[2, 3, 4]));
    w.push(S_ENDPGM);
    let bytes_a = words_to_bytes(&w);
    agrees(&bytes_a, &checked(&bytes_a, &nvidia_paired()).words, true, 64, &[(IN_BUF, 0x55)], &[2, 3, 4], "Bug 3 case A");
    checked(&bytes_a, &ShaderOptions { vgprs: 10, target: Target { wave64: Wave64::Native, nvidia_shapes: true, ..Target::default() }, ..ShaderOptions::default() });

    // Case B (Bug 4): 32-bit partial half-writes & overlapping pair writes in wave64.
    let mut wb = Vec::new();
    // 1. Low half overwritten (`s4 = 0`), high half (`s5`) must survive for lanes 32..63.
    wb.extend(asm("v_cmp_ge_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 32)]));
    wb.extend(asm("s_mov_b32", Some(Arg::S(4)), &[Arg::Code(128)]));
    wb.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128), Arg::Code(129), Arg::S(4)]));
    // 2. High half overwritten (`s7 = 0`), low half (`s6`) must survive for lanes 0..31.
    wb.extend(asm("v_cmp_lt_u32", Some(Arg::S(6)), &[Arg::V(0), Arg::Code(128 + 48)]));
    wb.extend(asm("s_mov_b32", Some(Arg::S(7)), &[Arg::Code(128)]));
    wb.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::Code(128), Arg::Code(129), Arg::S(6)]));
    // 3. VCC half-write (`s_mov_b32 vcc_lo, 0`), `v_cndmask` must keep `vcc_hi` (`s107`) live.
    wb.extend(asm("v_cmp_ge_u32", Some(Arg::S(106)), &[Arg::V(0), Arg::Code(128 + 16)]));
    wb.extend(asm("s_mov_b32", Some(Arg::S(106)), &[Arg::Code(128)]));
    wb.extend(asm("v_cndmask_b32", Some(Arg::V(3)), &[Arg::Code(128), Arg::Code(129), Arg::S(106)]));
    // 4. Elided SALU pair followed by low-half write (`s16 = 0`) -> SALU pair must materialize!
    wb.extend(asm("v_cmp_ge_u32", Some(Arg::S(12)), &[Arg::V(0), Arg::Code(128 + 8)]));
    wb.extend(asm("v_cmp_lt_u32", Some(Arg::S(14)), &[Arg::V(0), Arg::Code(128 + 56)]));
    wb.extend(asm("s_and_b64", Some(Arg::S(16)), &[Arg::S(12), Arg::S(14)]));
    wb.extend(asm("s_mov_b32", Some(Arg::S(16)), &[Arg::Code(128)]));
    wb.extend(asm("v_cndmask_b32", Some(Arg::V(4)), &[Arg::Code(128), Arg::Code(129), Arg::S(16)]));
    wb.extend(store_regs(6, &[1, 2, 3, 4]));
    wb.push(S_ENDPGM);
    let bytes_b = words_to_bytes(&wb);
    agrees(&bytes_b, &checked(&bytes_b, &nvidia_paired()).words, true, 64, &[], &[1, 2, 3, 4], "Bug 4 case B");
}

#[test]
fn paired_barrier_slice_vccz_data_loop_and_dispatch_threads_match_interpreter() {
    // Regression for:
    // 5. Paired compute `lower_block_inst_slice` around `s_barrier` must not drop masks or `SCC`
    //    needed in the post-barrier suffix of the same basic block.
    // 6. `src_vccz` (`Const(251)`) data operand on `v_cndmask_b32` alongside `vcc_lo` mask read
    //    must keep `VCC` materialized (both straight-line and in a divergent region).
    // 7. Loop-carried lane-mask + `SCC` across a backedge, and `dispatch_threads: true` not
    //    substituting `const_bool(true)` for `exec_lo` when `!modifies_exec`.
    const IN_BUF: u64 = 0x1000_0000;

    // Case A (Bug 5): paired compute [128, 1, 1] with masked branch containing pre-barrier
    // `v_cmp` + `s_and_b64` (setting SCC) -> `s_barrier` -> post-barrier reads of both.
    let mut w5 = Vec::new();
    w5.extend(asm("s_mov_b32", Some(Arg::S(4)), &[Arg::Code(129)])); // uniform non-zero
    w5.extend(asm("s_cmp_eq_u32", None, &[Arg::S(4), Arg::Code(128)]));
    w5.push(0xBF85_0000); // s_cbranch_scc1 -> patched to skip barrier block
    let skip_idx = w5.len() - 1;
    let body_start = w5.len();
    w5.extend(asm("v_cmp_lt_u32", Some(Arg::S(10)), &[Arg::V(0), Arg::Code(128 + 8)]));
    w5.extend(asm("s_and_b64", Some(Arg::S(12)), &[Arg::S(10), Arg::S(10)])); // sets SCC = (s10 != 0)
    w5.push(0xBF8A_0000); // s_barrier (splits block via lower_block_inst_slice!)
    w5.extend(asm("s_cselect_b32", Some(Arg::S(14)), &[Arg::Code(128 + 55), Arg::Code(128 + 11)]));
    w5.extend(asm("v_mov_b32", Some(Arg::V(3)), &[Arg::S(10)]));
    w5.extend(asm("v_mov_b32", Some(Arg::V(4)), &[Arg::S(14)]));
    let after_body = w5.len();
    w5[skip_idx] = 0xBF85_0000 | ((after_body - body_start) as u32 & 0xFFFF);
    w5.extend(store_regs(6, &[3, 4]));
    w5.push(S_ENDPGM);
    let bytes5 = words_to_bytes(&w5);
    let paired5 = checked(&bytes5, &ShaderOptions { workgroup_size: [128, 1, 1], ..nvidia_paired() });
    agrees(&bytes5, &paired5.words, true, 128, &[], &[3, 4], "Bug 5 v3, v4 (SCC)");

    // Case B (Bug 6): `v_cndmask_b32 v2, src_vccz, v3, vcc` both straight-line and in a region.
    let mut w6 = Vec::new();
    w6.extend(asm("v_mov_b32", Some(Arg::V(3)), &[Arg::Code(128 + 42)]));
    w6.extend(address(8, IN_BUF));
    // Straight-line: vcc = (lane < 0) -> 0 -> src_vccz = 1; v_cndmask picks src0 = src_vccz = 1!
    w6.extend(asm("v_cmp_lt_u32", Some(Arg::S(106)), &[Arg::V(0), Arg::Code(128)]));
    w6.extend([0xD501_0002, (106 << 18) | (259 << 9) | 251]); // v_cndmask_b32 v2, src_vccz, v3, vcc
    // Divergent region: vcc = (lane < 10) -> non-zero -> src_vccz = 0; v_cndmask picks 0 or 42!
    w6.extend(asm("v_cmpx_gt_u32", None, &[Arg::Code(128 + 16), Arg::V(0)]));
    w6.extend([0xDC30_8000, 0x017D_0008]); // global_load_dword v1
    w6.extend(asm("v_cmp_lt_u32", Some(Arg::S(106)), &[Arg::V(0), Arg::Code(128 + 10)]));
    w6.extend([0xD501_0004, (106 << 18) | (259 << 9) | 251]); // v_cndmask_b32 v4, src_vccz, v3, vcc
    w6.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::Code(193)]));
    w6.extend(store_regs(6, &[2, 4]));
    w6.push(S_ENDPGM);
    let bytes6 = words_to_bytes(&w6);
    agrees(&bytes6, &checked(&bytes6, &nvidia32(10)).words, false, 32, &[(IN_BUF, 7)], &[2, 4], "Bug 6 straight-line and in-region");

    // Case C: loop carrying lane-mask `s4` and `SCC` across the backedge into the loop header.
    let mut wl = Vec::new();
    wl.extend(asm("s_mov_b32", Some(Arg::S(5)), &[Arg::Code(128)]));
    wl.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::Code(128)]));
    wl.extend(asm("v_cmp_lt_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 12)]));
    wl.extend(asm("s_cmp_eq_u32", None, &[Arg::Code(128), Arg::Code(129)])); // initial SCC = 0
    let loop_hdr = wl.len();
    wl.extend(asm("s_cselect_b32", Some(Arg::S(7)), &[Arg::Code(128 + 10), Arg::Code(128 + 1)])); // reads SCC carried into header
    wl.extend(asm("v_cndmask_b32", Some(Arg::V(2)), &[Arg::Code(129), Arg::Code(130), Arg::S(4)]));
    wl.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::V(1), Arg::V(2)]));
    wl.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::S(7), Arg::V(1)]));
    wl.extend(asm("s_add_u32", Some(Arg::S(5)), &[Arg::S(5), Arg::Code(129)]));
    wl.extend(asm("s_cmp_lt_u32", None, &[Arg::S(5), Arg::Code(128 + 3)]));
    let rel = (loop_hdr as i32) - ((wl.len() + 1) as i32);
    wl.push(0xBF85_0000 | (rel as i16 as u16 as u32)); // s_cbranch_scc1 loop_hdr (carries SCC = 1 to header)
    wl.extend(store_by_lane(6, 1, OUT));
    wl.push(S_ENDPGM);
    let bytes_l = words_to_bytes(&wl);
    agrees(&bytes_l, &checked(&bytes_l, &nvidia32(10)).words, false, 32, &[], &[1], "loop-carried lane mask");

    // Case D: `dispatch_threads: true` (Compute sets `modifies_exec = true`, so `exec_active()`
    // reads the real `EXEC` bit and legitimately elides the `v_cmp` + `s_and_b32` ballots),
    // whereas `ShaderStage::Pixel` without `modifies_exec` has helper lanes with `EXEC = 0` and
    // MUST NOT elide `s_and_b32 s6, exec_lo, s4`.
    let mut wd = Vec::new();
    wd.extend(asm("v_cmp_lt_u32", Some(Arg::S(4)), &[Arg::V(0), Arg::Code(128 + 16)]));
    wd.extend(asm("s_and_b32", Some(Arg::S(6)), &[Arg::S(126), Arg::S(4)]));
    wd.extend(asm("v_cndmask_b32", Some(Arg::V(1)), &[Arg::Code(128 + 10), Arg::Code(128 + 20), Arg::S(6)]));
    wd.extend(store_by_lane(6, 1, OUT));
    wd.push(S_ENDPGM);
    let bytes_d = words_to_bytes(&wd);
    let compute = ShaderOptions { dispatch_threads: true, ..nvidia32(10) };
    let pixel = ShaderOptions { stage: ShaderStage::Pixel, wave64: false, vgprs: 10, target: Target { nvidia_shapes: true, ..Target::default() }, ..ShaderOptions::default() };
    translate_gfx10_to_spirv(&bytes_d, &ShaderOptions { target: Target { gfx: crate::HostGfx::Gfx11, ..Target::default() }, ..compute.clone() }).unwrap();
    translate_gfx10_to_spirv(&bytes_d, &ShaderOptions { target: Target::default(), ..pixel.clone() }).unwrap();
    checked(&bytes_d, &compute);
    checked(&bytes_d, &pixel);
}

#[test]
fn paired_intra_half_ops_safe_on_partial_mesh_warp() {
    // 48-thread Mesh workgroup under Wave64::Paired (with and without guarded_lane_shuffle):
    // warp 0 has 32 invocations (lanes 0..31) and warp 1 has 16 invocations (lanes 32..47).
    // Every intra-half shuffle targeting lanes 48..63 must avoid reading inactive invocations
    // (`simt::run_workgroup` panics on any shuffle from an inactive invocation) and return
    // zero or preserved vdst as required.
    let mut words: Vec<u32> = Vec::new();
    words.extend(s_mov(8, 0x7654_3210));
    words.extend(s_mov(9, 0xFEDC_BA98));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(0x1000), Arg::V(0)]));
    // v2 = (v0 ^ 16) << 2: swaps rows 0 <-> 1 in warp 0; targets inactive lanes 16..31 in warp 1.
    words.extend(asm("v_xor_b32", Some(Arg::V(2)), &[Arg::Lit(16), Arg::V(0)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(2)), &[Arg::Code(130), Arg::V(2)]));
    for dst in 6u8..=11 {
        words.extend(asm("v_or_b32", Some(Arg::V(dst)), &[Arg::Lit(0xDEAD_0000), Arg::V(0)]));
    }

    // 0: ds_bpermute_b32 v6, v2, v1
    words.extend([0xD800_0000 | (0x0B3 << 18), 2 | (1 << 8) | (6 << 24)]);
    words.extend(asm("v_and_b32", Some(Arg::V(3)), &[Arg::Lit(0x1E), Arg::V(0)]));
    words.extend(asm("v_lshlrev_b32", Some(Arg::V(3)), &[Arg::Code(130), Arg::V(3)]));
    words.extend([0xD800_0000 | (0x0B2 << 18), 3 | (1 << 8) | (7 << 24)]);
    // 2: ds_swizzle_b32 v8, v1 offset:0x401F (bitmode lane ^ 16 within 32-lane half)
    words.extend([0xD800_0000 | (0x035 << 18) | 0x401F, 1 | (8 << 24)]);
    // 3: v_permlanex16_b32 v9, v1, s8, s9 (fi=0, bound_ctrl=0 -> preserve sentinel)
    words.extend([0xD778_0000 | 9, (256 + 1) | (8 << 9) | (9 << 18)]);
    // 4: v_permlanex16_b32 v10, v1, s8, s9 bound_ctrl:1 (fi=0, bound_ctrl=1 -> 0)
    words.extend([0xD778_0000 | (2 << 11) | 10, (256 + 1) | (8 << 9) | (9 << 18)]);
    // 5: v_permlanex16_b32 v11, v1, s8, s9 fi:1 (fi=1, bound_ctrl=0 -> preserve sentinel on OOB)
    words.extend([0xD778_0000 | (1 << 11) | 11, (256 + 1) | (8 << 9) | (9 << 18)]);

    words.extend(asm("v_lshlrev_b32", Some(Arg::V(4)), &[Arg::Code(130), Arg::V(0)]));
    words.extend(asm("v_add_nc_u32", Some(Arg::V(4)), &[Arg::Lit(OUT as u32), Arg::V(4)]));
    words.extend(v_mov(5, (OUT >> 32) as u32));
    for (slot, reg) in (6u32..=11).enumerate() {
        let off = (slot as u32) * 0x100;
        words.extend([0xDC70_8000 | off, 0x007D_0000 | (reg << 8) | 4]);
    }
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);

    let want_zero = |lane: u32| if lane < 32 { 0x1000 + (lane ^ 16) } else { 0 };
    let want_scatter = |lane: u32| if lane & 1 == 0 { 0x1001 + lane } else { 0 };
    let want_keep = |lane: u32| {
        if lane < 32 {
            0x1000 + (lane ^ 16)
        } else {
            0xDEAD_0000 | lane
        }
    };
    let expected: [(&str, &dyn Fn(u32) -> u32); 6] = [
        ("ds_bpermute_b32", &want_zero),
        ("ds_permute_b32", &want_scatter),
        ("ds_swizzle_b32", &want_zero),
        ("v_permlanex16_preserve", &want_keep),
        ("v_permlanex16_zero", &want_zero),
        ("v_permlanex16_fi_preserve", &want_keep),
    ];
    for guarded in [false, true] {
        let target = Target { wave64: Wave64::Paired, guarded_lane_shuffle: guarded, ..Target::default() };
        let words = checked(&code, &ShaderOptions { vgprs: 16, user_sgpr_count: 4, target, ..mesh_opts(48) }).words;
        for (slot, (label, want)) in expected.iter().enumerate() {
            let want: Vec<u32> = (0..48u32).map(want).collect();
            assert_eq!(simt_lanes(&words, 48, OUT + 0x100 * slot as u64), want, "partial mesh warp {label} (guarded={guarded})");
        }
    }
}

#[test]
fn paired_uniform_w64_mesh_hoists_multi_exit_loop_and_dispatch() {

    // 128-thread Mesh shader (2 Wave64s) with a top-level `If(s_cbranch_execz)` containing a
    // multi-exit loop (`Exit(0)` for wave 0 on iter 1, `Exit(1)` for wave 1 on iter 2) followed
    // by a `Region::Dispatch` where both exit arms contain cross-half yields (`v_readfirstlane_b32`).
    let mut w: Vec<u32> = Vec::new();
    w.extend(v_mov(2, 0x5555));
    w.extend(s_mov(8, 2));
    // Outer `If(s_cbranch_execz)`: active on lanes 0..95 (wave 0 full, wave 1 half, lanes 96..127 off).
    w.extend(asm("v_cmp_gt_u32", None, &[Arg::Lit(96), Arg::V(0)]));
    w.push(sop1(0x24, 10, 106)); // s_and_saveexec_b64 s[10:11], vcc
    let br_outer = w.len();
    w.push(sopp(0x08, 0)); // s_cbranch_execz -> join_outer

    // Multi-exit loop inside hoisted arm:
    let loop_hdr = w.len();
    w.extend(asm("v_readfirstlane_b32", Some(Arg::S(4)), &[Arg::V(0)])); // wave 0 -> 0, wave 1 -> 64
    // Two independent FMAs in the hoisted arm exercise `fused_grouping` before a yield.
    w.extend(asm("v_fma_f32", Some(Arg::V(6)), &[Arg::V(0), Arg::V(0), Arg::V(0)]));
    w.extend(asm("v_fma_f32", Some(Arg::V(7)), &[Arg::V(0), Arg::V(0), Arg::V(0)]));
    w.extend(asm("s_cmp_eq_u32", None, &[Arg::S(4), Arg::Code(128)]));
    let br_exit0 = w.len();
    w.push(sopp(0x05, 0)); // s_cbranch_scc1 -> exit0 (wave 0 takes Exit(0))
    w.extend(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::Lit(10), Arg::V(2)]));
    w.extend(asm("s_add_u32", Some(Arg::S(8)), &[Arg::S(8), Arg::Lit(u32::MAX)]));
    w.extend(asm("s_cmp_eq_u32", None, &[Arg::S(8), Arg::Code(128)]));
    let br_exit1 = w.len();
    w.push(sopp(0x05, 0)); // s_cbranch_scc1 -> exit1 (wave 1 takes Exit(1) on iter 2)
    let br_back = w.len();
    w.push(sopp(0x02, (loop_hdr as i64 - br_back as i64 - 1) as i16)); // s_branch -> loop_hdr

    // Dispatch arm 0 (wave 0): cross-half yield + distinct write
    let exit0 = w.len();
    w[br_exit0] = sopp(0x05, (exit0 as i64 - br_exit0 as i64 - 1) as i16);
    w.extend(asm("v_add_nc_u32", Some(Arg::V(3)), &[Arg::Lit(1000), Arg::V(0)]));
    w.extend(asm("v_readfirstlane_b32", Some(Arg::S(5)), &[Arg::V(3)])); // reads 1000
    w.extend(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::S(5), Arg::V(0)]));
    let br_done0 = w.len();
    w.push(sopp(0x02, 0)); // s_branch -> join_outer

    // Dispatch arm 1 (wave 1): cross-half yield + distinct write
    let exit1 = w.len();
    w[br_exit1] = sopp(0x05, (exit1 as i64 - br_exit1 as i64 - 1) as i16);
    w.extend(asm("v_add_nc_u32", Some(Arg::V(3)), &[Arg::Lit(2000), Arg::V(0)]));
    w.extend(asm("v_readfirstlane_b32", Some(Arg::S(5)), &[Arg::V(3)])); // reads 2064
    w.extend(asm("v_add_nc_u32", Some(Arg::V(2)), &[Arg::S(5), Arg::V(2)]));

    let join_outer = w.len();
    w[br_outer] = sopp(0x08, (join_outer as i64 - br_outer as i64 - 1) as i16);
    w[br_done0] = sopp(0x02, (join_outer as i64 - br_done0 as i64 - 1) as i16);
    w.push(sop1(0x04, 126, 10)); // s_mov_b64 exec, s[10:11]
    w.push(sopp(0x0A, 0)); // s_barrier
    w.extend(store_by_lane(4, 2, OUT));
    // Keep v6/v7 live so fp_clean does not elide their fused_tiny settlement.
    w.extend([0xDC70_8000 | 0x400, 0x007D_0000 | (6 << 8) | 4]);
    w.extend([0xDC70_8000 | 0x800, 0x007D_0000 | (7 << 8) | 4]);
    w.push(S_ENDPGM);

    let opts = ShaderOptions { vgprs: 16, user_sgpr_count: 4, target: Target { wave64: Wave64::Paired, ..super::denormals::nvidia() }, ..mesh_opts(128) };
    let compiled = checked(&words_to_bytes(&w), &opts);
    let want: Vec<u32> = (0..128).map(|lane| if lane < 64 { 1000 + lane } else if lane < 96 { 0x5555 + 20 + 2064 } else { 0x5555 }).collect();
    assert_eq!(simt_lanes(&compiled.words, 128, OUT), want);
}

#[test]
fn paired_structured_w64_compute_uses_local_half_and_loop_recursion() {
    // Arrange
    let opts = ShaderOptions { vgprs: 16, user_sgpr_count: 4, workgroup_size: [128, 1, 1], target: paired_target(), ..ShaderOptions::default() };
    let append_store_v1 = |w: &mut Vec<u32>| {
        w.extend(store_by_lane(4, 1, OUT));
        w.push(S_ENDPGM);
    };

    // Case 1: Non-coop structured 128-thread Wave64 compute shader with a half-local diamond
    // (`40 > v0`) followed by a cross-half `v_readfirstlane_b32`. Wave 0 (lanes 0..63) diverges
    // across both halves; Wave 1 (lanes 64..127) skips the diamond entirely.
    let mut seq_words: Vec<u32> = Vec::new();
    seq_words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::V(0)]));
    seq_words.extend(asm("v_cmp_gt_u32", None, &[Arg::Lit(40), Arg::V(0)]));
    seq_words.push(sop1(0x24, 4, 106)); // s_and_saveexec_b64 s[4:5], vcc
    let br_idx = seq_words.len();
    seq_words.push(sopp(0x08, 0)); // s_cbranch_execz -> join
    seq_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(100), Arg::V(1)]));
    let join_idx = seq_words.len();
    seq_words[br_idx] = sopp(0x08, (join_idx as i64 - br_idx as i64 - 1) as i16);
    seq_words.push(sop1(0x04, 126, 4)); // s_mov_b64 exec, s[4:5]
    seq_words.extend(asm("v_readfirstlane_b32", Some(Arg::S(6)), &[Arg::V(1)]));
    seq_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::S(6), Arg::V(1)]));
    append_store_v1(&mut seq_words);

    // Case 2: Structured loop containing both an inner half-local diamond and a cross-half
    // `v_readfirstlane_b32` (preventing the whole loop from becoming half-local). Recursion into
    // `Region::Loop` must still keep the inner diamond half-local.
    let mut loop_words: Vec<u32> = Vec::new();
    loop_words.extend(s_mov(8, 2));
    loop_words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::V(0)]));
    let loop_hdr = loop_words.len();
    loop_words.extend(asm("v_cmp_gt_u32", None, &[Arg::Lit(40), Arg::V(0)]));
    loop_words.push(sop1(0x24, 4, 106)); // s_and_saveexec_b64 s[4:5], vcc
    let lbr_idx = loop_words.len();
    loop_words.push(sopp(0x08, 0)); // s_cbranch_execz -> ljoin
    loop_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(10), Arg::V(1)]));
    let ljoin_idx = loop_words.len();
    loop_words[lbr_idx] = sopp(0x08, (ljoin_idx as i64 - lbr_idx as i64 - 1) as i16);
    loop_words.push(sop1(0x04, 126, 4)); // s_mov_b64 exec, s[4:5]
    loop_words.extend(asm("v_readfirstlane_b32", Some(Arg::S(6)), &[Arg::V(1)]));
    loop_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::S(6), Arg::V(1)]));
    loop_words.extend(asm("s_add_u32", Some(Arg::S(8)), &[Arg::S(8), Arg::Lit(u32::MAX)]));
    loop_words.extend(asm("s_cmp_gt_u32", None, &[Arg::S(8), Arg::Code(128)]));
    let back_idx = loop_words.len();
    loop_words.push(sopp(0x05, (loop_hdr as i64 - back_idx as i64 - 1) as i16));
    append_store_v1(&mut loop_words);

    // Case 3: Soundness negative case exercising `exit_reconverges`. The leading diamond (`items[0]`)
    // narrows `exec` to `v0 >= 40` (only active in the high half of Wave 0) and leaves `exec`
    // narrowed on exit; the following `Region::Block` (`items[1]`) runs `v_readfirstlane_b32`
    // before restoring `exec`. `step_region` succeeds on `items[0]`, so `exit_reconverges` must
    // reject `items[0]` because non-uniform `exec` is live into `items[1]`.
    let mut cross_words: Vec<u32> = Vec::new();
    cross_words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::V(0)]));
    cross_words.extend(asm("v_cmp_le_u32", None, &[Arg::Lit(40), Arg::V(0)]));
    cross_words.push(sop1(0x24, 4, 106)); // s_and_saveexec_b64 s[4:5], vcc
    let cbr_idx = cross_words.len();
    cross_words.push(sopp(0x08, 0)); // s_cbranch_execz -> cjoin
    cross_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(100), Arg::V(1)]));
    let cjoin_idx = cross_words.len();
    cross_words[cbr_idx] = sopp(0x08, (cjoin_idx as i64 - cbr_idx as i64 - 1) as i16);
    cross_words.extend(asm("v_readfirstlane_b32", Some(Arg::S(6)), &[Arg::V(1)]));
    cross_words.push(sop1(0x04, 126, 4)); // s_mov_b64 exec, s[4:5]
    cross_words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::S(6), Arg::V(1)]));
    append_store_v1(&mut cross_words);

    let cases: [(&str, Vec<u32>, fn(u32) -> u32); 3] = [
        ("seq_diamond", seq_words, |lane| (if lane < 40 { lane + 100 } else { lane }) + if lane < 64 { 100 } else { 64 }),
        // Wave 0 adds lane 0's v1 each turn (10, then 30); wave 1 skips the diamond and adds lane 64's (64, then 128).
        ("loop_inner_diamond", loop_words, |lane| if lane < 64 { lane + 2 * (if lane < 40 { 10 } else { 0 }) + 40 } else { lane + 192 }),
        // Wave 1 has all lanes >= 40: v1 = lane + 100, lane 64's is 164.
        ("exit_reconverges_rejects_live_exec", cross_words, |lane| if lane < 40 { lane + 140 } else if lane < 64 { lane + 240 } else { lane + 264 }),
    ];
    for (name, words, want_lane) in cases {
        let got = simt_lanes(&checked(&words_to_bytes(&words), &opts).words, 128, OUT);
        assert_eq!(got, (0..128).map(want_lane).collect::<Vec<_>>(), "{name}");
    }
}

#[test]
fn nvidia_lane_arm_elides_redundant_exec_branch_and_matches_interpreter() {
    // Arrange: Wave32 compute shader with two single-block `empty_on_zero` arms guarded by
    // `s_cbranch_execz` — one partially active (lanes < 12) and one with all lanes masked off
    // (lanes > 100) so the all-zero EXEC path is exercised directly.

    let mut words: Vec<u32> = Vec::new();
    words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::V(0)]));
    // Arm 1: partial mask (lane < 12) -> add 100
    words.extend(asm("v_cmp_gt_u32", None, &[Arg::Lit(12), Arg::V(0)]));
    words.extend(asm("s_and_saveexec_b32", Some(Arg::S(4)), &[Arg::S(106)]));
    let br1 = words.len();
    words.push(sopp(0x08, 0)); // s_cbranch_execz -> join1
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(100), Arg::V(1)]));
    let join1 = words.len();
    words[br1] = sopp(0x08, (join1 as i64 - br1 as i64 - 1) as i16);
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::S(4)]));

    // Arm 2: empty mask (lane > 100) -> add 999 (must be a no-op for all 32 lanes)
    words.extend(asm("v_cmp_lt_u32", None, &[Arg::Lit(100), Arg::V(0)]));
    words.extend(asm("s_and_saveexec_b32", Some(Arg::S(4)), &[Arg::S(106)]));
    let br2 = words.len();
    words.push(sopp(0x08, 0)); // s_cbranch_execz -> join2
    words.extend(asm("v_add_nc_u32", Some(Arg::V(1)), &[Arg::Lit(999), Arg::V(1)]));
    let join2 = words.len();
    words[br2] = sopp(0x08, (join2 as i64 - br2 as i64 - 1) as i16);
    words.extend(asm("s_mov_b32", Some(Arg::S(126)), &[Arg::S(4)]));

    // Store v1 per lane
    words.extend(store_by_lane(4, 1, OUT));
    words.push(S_ENDPGM);
    let code = words_to_bytes(&words);

    let base = ShaderOptions { vgprs: 16, user_sgpr_count: 4, target: paired_target(), ..super::single_wave32() };
    checked(&code, &base);
    let nv = checked(&code, &ShaderOptions { target: Target { nvidia_shapes: true, ..paired_target() }, ..base });
    // Both outer `s_cbranch_execz` branches are elided on `nvidia_shapes`, while every lane matches the exact console result.
    assert_eq!(simt_lanes(&nv.words, 32, OUT), (0..32).map(|lane| if lane < 12 { lane + 100 } else { lane }).collect::<Vec<u32>>());
}

#[test]
fn nvidia_mbcnt_full_mask_collapses_and_matches_interpreter() {
    // Arrange
    let build_prog = |include_hi: bool| {
        let mut words: Vec<u32> = Vec::new();
        words.extend(asm("v_mbcnt_lo_u32_b32", Some(Arg::V(1)), &[Arg::Code(193), Arg::Lit(7)]));
        if include_hi {
            words.extend(asm("v_mbcnt_hi_u32_b32", Some(Arg::V(1)), &[Arg::Code(193), Arg::V(1)]));
        }
        words.extend(store_by_lane(4, 1, OUT));
        words.push(S_ENDPGM);
        words_to_bytes(&words)
    };

    let cases = [
        ("wave32 lo only", false, false, 32u32),
        ("wave32 lo+hi", false, true, 32u32),
        ("wave64 paired lo only", true, false, 64u32),
        ("wave64 paired lo+hi", true, true, 64u32),
    ];

    for (name, wave64, include_hi, lanes) in cases {
        let target = Target { nvidia_shapes: true, ..paired_target() };
        let opts = ShaderOptions { wave64, vgprs: 16, user_sgpr_count: 4, workgroup_size: [lanes, 1, 1], target, ..ShaderOptions::default() };
        let want: Vec<u32> = (0..lanes).map(|lane| if include_hi { 7 + lane } else { 7 + lane.min(32) }).collect();
        assert_eq!(simt_lanes(&checked(&build_prog(include_hi), &opts).words, lanes as usize, OUT), want, "{name}");
    }
}

#[test]
fn nvidia_compute_early_return_structures_without_state_machine() {
    // Arrange: chain of 6 diamonds whose arms can early-exit to a shared trailing `s_endpgm`,
    // blowing `cfg.plan()`'s duplication budget into `StateMachine` while `plan_with_returns()`
    // structures linearly.

    let mut words: Vec<u32> = Vec::new();
    words.extend(asm("s_mov_b32", Some(Arg::S(2)), &[Arg::Code(128)]));
    words.extend(s_mov(1, 5));
    let mut end_jumps = Vec::new();
    for _ in 0..8 {
        words.extend(asm("s_cmp_eq_u32", None, &[Arg::S(0), Arg::Code(128)]));
        let br_else = words.len();
        words.push(0);
        words.extend(asm("s_cmp_eq_u32", None, &[Arg::S(1), Arg::Code(128)]));
        end_jumps.push(words.len());
        words.push(0);
        words.extend(asm("s_add_u32", Some(Arg::S(2)), &[Arg::S(2), Arg::Code(129)]));
        let jmp_merge = words.len();
        words.push(0);
        let else_pos = words.len();
        words.extend(asm("s_cmp_eq_u32", None, &[Arg::S(1), Arg::Code(129)]));
        end_jumps.push(words.len());
        words.push(0);
        words.extend(asm("s_add_u32", Some(Arg::S(2)), &[Arg::S(2), Arg::Code(130)]));
        let merge_pos = words.len();
        let rel = |from: usize, to: usize| ((to as isize - (from as isize + 1)) as i16 as u16) as u32;
        words[br_else] = 0xBF85_0000 | rel(br_else, else_pos); // s_cbranch_scc1
        words[jmp_merge] = 0xBF82_0000 | rel(jmp_merge, merge_pos); // s_branch
    }
    words.extend(asm("v_mov_b32", Some(Arg::V(1)), &[Arg::S(2)]));
    words.extend(store_by_lane(4, 1, OUT));
    let end = words.len();
    words.push(S_ENDPGM);
    for from in end_jumps {
        let rel = ((end as isize - (from as isize + 1)) as i16 as u16) as u32;
        words[from] = 0xBF85_0000 | rel; // s_cbranch_scc1 -> shared s_endpgm
    }
    let code = words_to_bytes(&words);
    let opts = ShaderOptions { vgprs: 16, user_sgpr_count: 4, target: Target { nvidia_shapes: true, ..paired_target() }, ..super::single_wave32() };
    // s0 == 0 takes the else arm (+2) in all 8 diamonds -> s2 == 16.
    assert_eq!(simt_lanes(&checked(&code, &opts).words, 32, OUT), vec![16; 32]);
}
