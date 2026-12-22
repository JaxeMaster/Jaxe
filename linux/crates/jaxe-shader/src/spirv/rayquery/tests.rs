use super::*;
use crate::spirv::ops::*;
use crate::spirv::tests::{spirv_insts, spirv_ops};
use crate::spirv::{HostGfx, RayNodes, ShaderOptions, Target, translate_gfx10_to_spirv};

fn spirv_val(words: &[u32]) -> Result<(), String> {
    use crate::spirv::tests::{validate_spirv, words_to_bytes};
    validate_spirv(&words_to_bytes(words), "vulkan1.4")
}

fn spirv_opcodes(words: &[u32]) -> Vec<u32> {
    spirv_ops(words).map(|(op, _)| op).collect()
}

struct Gfx10Asm {
    words: Vec<u32>,
}

impl Gfx10Asm {
    fn new() -> Self {
        Self { words: Vec::new() }
    }

    fn pos(&self) -> usize {
        self.words.len()
    }

    fn bytes(&self) -> Vec<u8> {
        self.words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn push(&mut self, w: u32) {
        self.words.push(w);
    }

    fn sop2(&mut self, op: u32, sdst: u32, ssrc0: u32, ssrc1: u32, lit: Option<u32>) {
        self.push(0x8000_0000 | (op << 23) | (sdst << 16) | (ssrc1 << 8) | ssrc0);
        if let Some(l) = lit {
            self.push(l);
        }
    }

    fn sop1(&mut self, op: u32, sdst: u32, ssrc0: u32, lit: Option<u32>) {
        self.push(0xBE80_0000 | (sdst << 16) | (op << 8) | ssrc0);
        if let Some(l) = lit {
            self.push(l);
        }
    }

    fn sopc(&mut self, op: u32, ssrc0: u32, ssrc1: u32, lit: Option<u32>) {
        self.push(0xBF00_0000 | (op << 16) | (ssrc1 << 8) | ssrc0);
        if let Some(l) = lit {
            self.push(l);
        }
    }

    fn sopp(&mut self, op: u32, imm: i16) -> usize {
        let at = self.pos();
        self.push(0xBF80_0000 | (op << 16) | (imm as u16 as u32));
        at
    }

    fn patch_branch(&mut self, at: usize, target_word: usize) {
        let delta = (target_word as isize) - ((at + 1) as isize);
        let imm = i16::try_from(delta).expect("branch offset fits i16") as u16 as u32;
        self.words[at] = (self.words[at] & 0xFFFF_0000) | imm;
    }

    fn vop1(&mut self, op: u32, vdst: u32, src0: u32, lit: Option<u32>) {
        self.push(0x7E00_0000 | (vdst << 17) | (op << 9) | src0);
        if let Some(l) = lit {
            self.push(l);
        }
    }

    fn vop2(&mut self, op: u32, vdst: u32, src0: u32, vsrc1: u32, lit: Option<u32>) {
        self.push((op << 25) | (vdst << 17) | (vsrc1 << 9) | src0);
        if let Some(l) = lit {
            self.push(l);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn vop3(&mut self, op: u32, dst: u32, sdst: u32, src0: u32, src1: u32, src2: u32, neg: u32) {
        self.push(0xD400_0000 | (op << 16) | (sdst << 8) | dst);
        self.push((neg << 29) | (src2 << 18) | (src1 << 9) | src0);
    }

    #[allow(clippy::too_many_arguments)]
    fn vop3_lit(&mut self, op: u32, dst: u32, sdst: u32, src0: u32, src1: u32, src2: u32, lit: u32) {
        self.vop3(op, dst, sdst, src0, src1, src2, 0);
        self.push(lit);
    }

    fn global_load(&mut self, op: u32, vdst: u32, vaddr: u32, saddr: u32, off: u32) {
        self.push(0xDC00_8000 | (op << 18) | (off & 0xFFF));
        self.push((vdst << 24) | (saddr << 16) | vaddr);
    }

    fn global_store(&mut self, op: u32, vaddr: u32, vdata: u32, saddr: u32, off: u32) {
        self.push(0xDC00_8000 | (op << 18) | (off & 0xFFF));
        self.push((saddr << 16) | (vdata << 8) | vaddr);
    }

    fn bvh64(&mut self, vdst: u32, vaddr: u32, srsrc: u32) {
        let op = 0xE7u32;
        self.push(0xF000_0000 | ((op & 0x7F) << 18) | (0xF << 8) | ((op >> 7) & 1));
        self.push(((srsrc >> 2) << 16) | (vdst << 8) | vaddr);
    }
}

const fn vreg(n: u32) -> u32 {
    256 + n
}
const fn iconst(n: u32) -> u32 {
    128 + n
}

enum Accept {
    Closest,
    Callback { wave64: bool, body: fn(&mut Gfx10Asm) },
    /// An opaque hit ends the search, a non-opaque one where `body` commits it.
    FirstHit { body: fn(&mut Gfx10Asm) },
}

fn walk_inputs(zeroed: &[u32]) -> Gfx10Asm {
    let mut a = Gfx10Asm::new();
    a.sop2(0x21, 6, 2, iconst(8), None);
    a.sop2(0x0E, 8, 2, 0xFF, Some(0xFFFF_FF00));
    a.sop2(0x0E, 9, 3, 0xFF, Some(0x0000_FFFF));
    a.vop2(0x1A, 1, iconst(8), 0, None);
    a.global_load(0x0E, 2, 1, 0, 0);
    a.global_load(0x0E, 6, 1, 0, 16);
    for &v in zeroed {
        a.vop1(0x01, v, iconst(0), None);
    }
    a
}

fn walk(a: &mut Gfx10Asm, tlas_srsrc: u32, shr8_s: u32, [hit_inst_v, hit_tri_v]: [u32; 2], accept: Accept) {
    let zero = iconst(0);
    for (v, src) in [(20, shr8_s), (21, shr8_s + 1), (22, iconst(1)), (23, vreg(8)), (hit_inst_v, zero), (hit_tri_v, zero), (26, zero), (27, zero)] {
        a.vop1(0x01, v, src, None);
    }
    a.vop1(0x01, 28, 0xFF, Some(0xFF));
    a.vop1(0x01, 35, 0xFF, Some(0xFE));
    for v in [29, 30, 31] {
        a.vop1(0x01, v, zero, None);
    }
    for k in 0..6 {
        a.vop1(0x01, 13 + k, vreg(2 + k), None);
    }
    a.vop1(0x01, 19, zero, None);

    let hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(20), 0, 0);
    a.vop3(0x30F, 10, 106, vreg(10), vreg(22), 0, 0);
    a.vop1(0x01, 12, vreg(23), None);
    a.bvh64(40, 10, tlas_srsrc);

    a.vop2(0x16, 44, iconst(3), 22, None);
    a.vop3(0x0C2, 10, 0, iconst(6), vreg(44), 0, 0);
    a.vop3(0x101, 30, 0, vreg(30), vreg(22), 10, 0);
    a.vop3(0x101, 31, 0, vreg(22), vreg(31), 10, 0);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 20, 0, vreg(20), vreg(47), 10, 0);
    a.vop3(0x101, 21, 0, vreg(21), vreg(48), 10, 0);
    a.vop1(0x01, 22, vreg(40), None);

    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop2(0x09, 51, iconst(0), 46, None);
    a.vop3(0x371, 52, 0, vreg(51), iconst(3), iconst(0), 0);
    a.vop2(0x1A, 53, iconst(2), 52, None);
    a.vop3(0x14A, 29, 0, iconst(60), vreg(53), vreg(29), 0);

    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop3(0x149, 56, 0, vreg(29), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(23), 0, 0);
    a.vop2(0x08, 57, vreg(54), 42, None);
    a.vop2(0x08, 58, vreg(54), 43, None);
    a.vop3(0x001, 16, 0, iconst(0), vreg(54), 0, 0);
    a.vop3_lit(0x101, 59, 0, 0xFF, vreg(35), 16, 0xFF);
    a.vop2(0x1D, 60, vreg(59), 56, None);

    match accept {
        Accept::Closest => {
            for (v, src) in [(23, 55), (hit_inst_v, 30), (hit_tri_v, 31), (26, 57), (27, 58), (28, 60)] {
                a.vop1(0x01, v, vreg(src), None);
            }
        }
        Accept::Callback { wave64, body } => {
            a.sop1(if wave64 { 0x04 } else { 0x03 }, 18, 126, None);
            a.vop3(0x0D5, 126, 0, iconst(1), vreg(46), 0, 0);
            let skip = a.sopp(0x08, 0);
            body(a);
            let after = a.pos();
            a.patch_branch(skip, after);
            a.sop2(if wave64 { 0x11 } else { 0x10 }, 126, 126, 18, None);
        }
        Accept::FirstHit { body } => {
            a.vop1(0x01, 61, iconst(0), None);
            a.sop1(0x03, 18, 126, None);
            a.vop3(0x0D5, 126, 0, iconst(1), vreg(46), 0, 0);
            let skip = a.sopp(0x08, 0);
            body(a);
            let after = a.pos();
            a.patch_branch(skip, after);
            a.sop2(0x10, 126, 126, 18, None);
            a.vop3(0x0C5, 106, 0, iconst(3), vreg(61), 0, 0); // v_cmp_ne_u32 vcc_lo, 3, v61
        }
    }
    let latch = a.sopp(0x09, 0);
    a.patch_branch(latch, hdr);
}

fn commit_where(a: &mut Gfx10Asm, mask: u32) {
    for (v, src) in [(23, 55), (24, 30), (25, 31), (26, 57), (27, 58), (28, 60)] {
        a.vop3(0x101, v, 0, vreg(v), vreg(src), mask, 0);
    }
}

fn commit_above_0_3(a: &mut Gfx10Asm) {
    a.vop2(0x25, 32, iconst(1), 32, None);
    a.vop3_lit(0x006, 20, 0, vreg(57), 0xFF, 0, 0.3f32.to_bits());
    commit_where(a, 20);
}

fn build_synthetic_bvh64_shader(with_callback: bool, wave64: bool) -> Vec<u8> {
    let mut a = walk_inputs(&[32, 33, 34]);
    let accept = if with_callback { Accept::Callback { wave64, body: commit_above_0_3 } } else { Accept::Closest };
    walk(&mut a, 2, 6, [24, 25], accept);

    instance_address(&mut a, 24, MASKED_TLAS);
    for (op, dst, offset) in [(0x0C, 70, 48), (0x0C, 71, 52), (0x0C, 72, 112), (0x0E, 76, 0), (0x0E, 80, 16), (0x0E, 84, 32), (0x0C, 73, 60)] {
        a.global_load(op, dst, 64, 0x7D, offset);
    }
    triangle_address(&mut a);
    a.global_load(0x0C, 74, 68, 0x7D, 48);
    a.global_load(0x0C, 75, 68, 0x7D, 52);
    for k in 0..3 {
        let at = 100 + 3 * k;
        a.vop2(0x0B, at, iconst(12), 24 + k, None);
        a.vop2(0x25, at + 1, vreg(68), at, None);
        a.vop1(0x01, at + 2, vreg(69), None);
        a.global_load(0x0F, 88 + 3 * k, at + 1, 0x7D, 0);
    }
    a.vop2(0x04, 97, vreg(91), 88, None);
    a.vop2(0x04, 98, vreg(94), 88, None);
    a.vop3(0x141, 99, 0, vreg(97), vreg(98), vreg(98), 4);

    let stored = [24, 23, 26, 27, 28, 70, 71, 72].into_iter().chain(76..=87).chain([74, 75]).chain(88..=96).chain([32]);
    for (k, v) in (0..).zip(stored) {
        a.global_store(0x1C, 1, v, 0, 32 + k * 4);
    }
    a.sopp(0x01, 0);
    a.bytes()
}

fn structures_compute_options() -> ShaderOptions {
    ShaderOptions {
        stage: crate::spirv::ShaderStage::Compute,
        wave64: false,
        vgprs: 112,
        user_sgpr_count: 6,
        workgroup_size: [32, 1, 1],
        target: Target {
            ray_nodes: RayNodes::Structures,
            ..Target::default()
        },
        ..ShaderOptions::default()
    }
}

#[test]
fn synthetic_bvh64_opaque_lifts_all_attr_landmines_and_respects_flags() {
    let code = build_synthetic_bvh64_shader(false, false);
    let mut opts = structures_compute_options();
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate lifted opaque bvh64");
    assert!(
        !compiled.uses_bvh64,
        "lifted query must not emit software bvh64 fallback"
    );
    let ops = spirv_opcodes(&compiled.words);
    for (name, op) in [
        ("OpConvertUToAccelerationStructureKHR", OP_CONVERT_U_TO_ACCELERATION_STRUCTURE_KHR),
        ("OpRayQueryInitializeKHR", OP_RAY_QUERY_INITIALIZE_KHR),
        ("OpRayQueryProceedKHR", OP_RAY_QUERY_PROCEED_KHR),
        ("OpRayQueryGetIntersectionTypeKHR", OP_RAY_QUERY_GET_INTERSECTION_TYPE_KHR),
        ("OpRayQueryGetIntersectionTKHR", OP_RAY_QUERY_GET_INTERSECTION_T_KHR),
        ("OpRayQueryGetIntersectionBarycentricsKHR", OP_RAY_QUERY_GET_INTERSECTION_BARYCENTRICS_KHR),
        ("OpRayQueryGetIntersectionFrontFaceKHR", OP_RAY_QUERY_GET_INTERSECTION_FRONT_FACE_KHR),
        ("OpRayQueryGetIntersectionInstanceCustomIndexKHR (6019)", OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_CUSTOM_INDEX_KHR),
        ("OpRayQueryGetIntersectionInstanceIdKHR (6020)", OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_ID_KHR),
        ("OpRayQueryGetIntersectionInstanceShaderBindingTableRecordOffsetKHR (6021)", OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_SBT_OFFSET_KHR),
        ("OpRayQueryGetIntersectionGeometryIndexKHR", OP_RAY_QUERY_GET_INTERSECTION_GEOMETRY_INDEX_KHR),
        ("OpRayQueryGetIntersectionPrimitiveIndexKHR", OP_RAY_QUERY_GET_INTERSECTION_PRIMITIVE_INDEX_KHR),
        ("OpRayQueryGetIntersectionObjectToWorldKHR", OP_RAY_QUERY_GET_INTERSECTION_OBJECT_TO_WORLD_KHR),
        ("OpRayQueryGetIntersectionTriangleVertexPositionsKHR", OP_RAY_QUERY_GET_INTERSECTION_TRIANGLE_VERTEX_POSITIONS_KHR),
    ] {
        assert!(ops.contains(&op), "expected {name} ({op}) in lifted SPIR-V");
    }
    spirv_val(&compiled.words).expect("lifted opaque bvh64 must pass spirv-val");

    opts.target.ray_nodes = RayNodes::Native;
    let native = translate_gfx10_to_spirv(&code, &opts).expect("translate native bvh64");
    assert!(native.uses_bvh64, "RayNodes::Native must keep native bvh64 path");
    assert!(
        !spirv_opcodes(&native.words).contains(&OP_RAY_QUERY_INITIALIZE_KHR),
        "RayNodes::Native must not emit RayQueryKHR"
    );
}

#[test]
fn callback_walks_lift_in_wave32_wave64_and_paired_wave64() {
    for (wave64, paired) in [(false, false), (true, false), (true, true)] {
        let code = build_synthetic_bvh64_shader(true, wave64);
        let mut opts = ShaderOptions {
            wave64,
            workgroup_size: [if wave64 { 64 } else { 32 }, 1, 1],
            ..structures_compute_options()
        };
        if paired {
            opts.target.wave64 = crate::spirv::Wave64::Paired;
        }
        let case = format!("wave64 {wave64}, paired {paired}");
        let compiled = translate_gfx10_to_spirv(&code, &opts).unwrap_or_else(|e| panic!("{case}: translate failed: {e}"));
        assert!(!compiled.uses_bvh64, "{case}");
        let ops = spirv_opcodes(&compiled.words);
        for op in [OP_RAY_QUERY_INITIALIZE_KHR, OP_RAY_QUERY_PROCEED_KHR, OP_RAY_QUERY_CONFIRM_INTERSECTION_KHR] {
            assert!(ops.contains(&op), "{case}: no {op}");
        }
        assert!(paired || ops.contains(&OP_GROUP_NON_UNIFORM_BALLOT), "{case}: the Proceed() loop must run the wave in lockstep");
        spirv_val(&compiled.words).unwrap_or_else(|e| panic!("{case}: spirv-val failed: {e}"));
    }
}

fn commit_candidate_attrs(a: &mut Gfx10Asm) {
    a.vop2(0x16, 80, iconst(3), 30, None);
    a.vop1(0x01, 81, iconst(0), None);
    a.vop3(0x2FF, 80, 0, iconst(6), vreg(80), 0, 0);
    a.vop3(0x30F, 82, 106, 8, vreg(80), 0, 0);
    a.vop1(0x01, 83, 9, None);
    a.global_load(0x0C, 84, 82, 0x7D, 48);
    a.global_load(0x0C, 85, 82, 0x7D, 60);

    a.vop1(0x01, 86, iconst(0), None);
    a.vop3(0x2FF, 87, 0, iconst(8), vreg(85), 0, 0);
    a.vop2(0x16, 89, iconst(3), 31, None);
    a.vop1(0x01, 90, iconst(0), None);
    a.vop3(0x2FF, 89, 0, iconst(6), vreg(89), 0, 0);
    a.vop3(0x30F, 89, 106, vreg(87), vreg(89), 0, 0);
    a.vop1(0x01, 90, vreg(88), None);
    a.global_load(0x0C, 91, 89, 0x7D, 48);
    a.global_load(0x0C, 92, 89, 0x7D, 52);

    a.vop2(0x1B, 93, iconst(15), 84, None);
    a.vop2(0x16, 94, iconst(8), 91, None);
    a.vop2(0x25, 93, vreg(93), 94, None);
    a.vop2(0x25, 93, vreg(93), 92, None);
    a.vop2(0x25, 93, iconst(1), 93, None);
    a.vop2(0x25, 32, vreg(32), 93, None);
    a.vop3(0x0C2, 20, 0, iconst(1), vreg(92), 0, 0);
    commit_where(a, 20);
}

fn build_synthetic_bvh64_callback_cand_attrs_shader(wave64: bool) -> Vec<u8> {
    let mut a = walk_inputs(&[32, 33, 34]);
    walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64, body: commit_candidate_attrs });
    for (v, offset) in [(24, 32), (23, 36), (32, 40)] {
        a.global_store(0x1C, 1, v, 0, offset);
    }
    a.sopp(0x01, 0);
    a.bytes()
}

#[test]
fn callbacks_read_candidate_attributes_from_the_query() {
    for wave64 in [false, true] {
        let code = build_synthetic_bvh64_callback_cand_attrs_shader(wave64);
        let opts = ShaderOptions {
            wave64,
            vgprs: 100,
            workgroup_size: [if wave64 { 64 } else { 32 }, 1, 1],
            ..structures_compute_options()
        };
        let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate cand-attr callback");
        let ops = spirv_opcodes(&compiled.words);
        assert!(ops.contains(&OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_CUSTOM_INDEX_KHR));
        assert!(ops.contains(&OP_RAY_QUERY_GET_INTERSECTION_GEOMETRY_INDEX_KHR));
        assert!(ops.contains(&OP_RAY_QUERY_GET_INTERSECTION_PRIMITIVE_INDEX_KHR));
        spirv_val(&compiled.words).expect("cand-attr callback must pass spirv-val");
    }
}

#[test]
fn dyn_ray_flags_strips_primitive_culling_and_conflicting_bits() {
    let mut a = walk_inputs(&[]);
    a.global_load(0x0C, 36, 1, 0, 32); // dynamic RayFlags register `v36`

    a.vop1(0x01, 20, 6, None);
    a.vop1(0x01, 21, 7, None);
    a.vop1(0x01, 22, iconst(1), None);
    a.vop1(0x01, 23, vreg(8), None);
    a.vop1(0x01, 24, iconst(0), None);
    a.vop1(0x01, 29, iconst(0), None);
    a.vop1(0x01, 30, iconst(0), None);
    a.vop1(0x01, 31, iconst(0), None);
    a.vop1(0x01, 35, 0xFF, Some(0xFE));

    a.vop1(0x01, 13, vreg(2), None);
    a.vop1(0x01, 14, vreg(3), None);
    a.vop1(0x01, 15, vreg(4), None);
    a.vop1(0x01, 16, vreg(5), None);
    a.vop1(0x01, 17, vreg(6), None);
    a.vop1(0x01, 18, vreg(7), None);
    a.vop1(0x01, 19, iconst(0), None);

    let hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(20), 0, 0);
    a.vop3(0x30F, 10, 106, vreg(10), vreg(22), 0, 0);
    a.vop1(0x01, 12, vreg(23), None);
    a.bvh64(40, 10, 2);

    a.vop2(0x16, 44, iconst(3), 22, None);
    a.vop3(0x0C2, 10, 0, iconst(6), vreg(44), 0, 0);
    a.vop3(0x101, 30, 0, vreg(30), vreg(22), 10, 0);
    a.vop3(0x101, 31, 0, vreg(22), vreg(31), 10, 0);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 20, 0, vreg(20), vreg(47), 10, 0);
    a.vop3(0x101, 21, 0, vreg(21), vreg(48), 10, 0);
    a.vop1(0x01, 22, vreg(40), None);

    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop3(0x149, 61, 0, vreg(36), iconst(4), iconst(2), 0); // v_bfe_i32 v61, v36, 4, 2
    a.vop2(0x12, 62, 193, 61, None); // v_max_i32 v62, -1, v61 (193 = inline -1)
    a.vop2(0x09, 51, vreg(62), 46, None); // v_mul_i32_i24 v51, v62, v46
    a.vop3(0x371, 52, 0, vreg(51), iconst(3), iconst(4), 0); // v_and_or_b32 v52, v51, 3, 4 (FORCE_OPAQUE=0x01)
    a.vop2(0x1A, 53, iconst(2), 52, None);
    a.vop3(0x14A, 29, 0, iconst(60), vreg(53), vreg(29), 0);

    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop3(0x149, 56, 0, vreg(29), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(23), 0, 0);
    a.vop1(0x01, 23, vreg(55), None);
    a.vop1(0x01, 24, vreg(30), None);
    let latch = a.sopp(0x09, 0);
    a.patch_branch(latch, hdr);
    a.global_store(0x1C, 1, 24, 0, 36);
    a.global_store(0x1C, 1, 23, 0, 40);
    a.sopp(0x01, 0);

    let code = a.bytes();

    let opts = ShaderOptions { vgprs: 72, ..structures_compute_options() };
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate dyn_ray_flags");
    let consts: Vec<_> = spirv_ops(&compiled.words)
        .filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3)
        .map(|(_, a)| a[2])
        .collect();
    assert!(
        consts.contains(&0xF1),
        "expected dyn_ray_flags mask 0xF1 (strips 0x08/0x100/0x200, conflicting FORCE_NON_OPAQUE=0x02 \
         and ACCEPT_FIRST_HIT_AND_END_SEARCH=0x04, because the committed hit's distance is read)"
    );
    assert!(
        !consts.contains(&0x1FF),
        "must not emit 0x1FF mask allowing unenabled SkipTrianglesKHR (0x100)"
    );
    spirv_val(&compiled.words).expect("dyn_ray_flags shader must pass spirv-val");
}

#[test]
fn non_rt_shader_keeps_identical_spirv_under_structures() {
    let mut a = Gfx10Asm::new();
    a.global_store(0x1C, 0, 1, 0, 0);
    a.sopp(0x01, 0);
    let code = a.bytes();

    let mut opts = ShaderOptions {
        stage: crate::spirv::ShaderStage::Compute,
        wave64: false,
        vgprs: 8,
        user_sgpr_count: 4,
        workgroup_size: [32, 1, 1],
        target: Target {
            ray_nodes: RayNodes::Native,
            ..Target::default()
        },
        ..ShaderOptions::default()
    };
    let native = translate_gfx10_to_spirv(&code, &opts).expect("translate RayNodes::Native");
    opts.target.ray_nodes = RayNodes::Structures;
    let structures = translate_gfx10_to_spirv(&code, &opts).expect("translate RayNodes::Structures");
    assert_eq!(
        native.words, structures.words,
        "non-RT shader SPIR-V must remain bit-identical under RayNodes::Structures"
    );
}

#[test]
fn fspx_shipped_bvh64_idioms_lift_and_validate() {
    let mut a = Gfx10Asm::new();

    a.sop2(0x21, 6, 2, iconst(8), None); // s_lshr_b64 s[6:7], s[2:3], 8
    a.sop2(0x25, 10, iconst(40), iconst(8), None); // s_bfm_b64 s[10:11], 40, 8 (mask ~0xff)
    a.sop2(0x0F, 12, 2, 10, None); // s_and_b64 s[12:13], s[2:3], s[10:11]
    a.sop1(0x04, 8, 12, None); // s_mov_b64 s[8:9], s[12:13]

    a.vop2(0x1A, 1, iconst(8), 0, None);
    a.global_load(0x0E, 2, 1, 0, 0);
    a.global_load(0x0E, 6, 1, 0, 16);

    a.vop1(0x01, 20, 6, None);
    a.vop1(0x01, 21, 7, None);
    a.vop1(0x01, 22, iconst(1), None);
    a.vop1(0x01, 23, vreg(8), None);
    a.vop1(0x01, 24, iconst(0), None); // hit_tri
    a.vop1(0x01, 25, iconst(0), None); // hit_inst
    a.vop1(0x01, 26, iconst(0), None); // hit_u
    a.vop1(0x01, 27, iconst(0), None); // hit_v
    a.vop1(0x01, 29, iconst(0), None); // flags
    a.vop1(0x01, 30, iconst(0), None); // cur_tri
    a.vop1(0x01, 31, iconst(0), None); // cur_inst

    a.vop1(0x01, 13, vreg(2), None);
    a.vop1(0x01, 14, vreg(3), None);
    a.vop1(0x01, 15, vreg(4), None);
    a.vop1(0x01, 16, vreg(5), None);
    a.vop1(0x01, 17, vreg(6), None);
    a.vop1(0x01, 18, vreg(7), None);
    a.vop1(0x01, 19, iconst(0), None);

    let hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(20), 0, 0);
    a.vop3(0x30F, 10, 106, vreg(10), vreg(22), 0, 0);
    a.vop1(0x01, 12, vreg(23), None);
    a.bvh64(40, 10, 2);

    a.vop2(0x16, 44, iconst(3), 22, None);
    a.vop3(0x082, 10, 0, iconst(6), vreg(44), 0, 0); // v_cmp_eq_i32 s10, 6, v44
    a.vop3(0x101, 30, 0, vreg(30), vreg(22), 10, 0);
    a.vop3(0x101, 31, 0, vreg(22), vreg(31), 10, 0);
    a.global_load(0x0E, 60, 10, 0x7D, 76);
    a.global_load(0x0E, 64, 10, 0x7D, 92);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 20, 0, vreg(20), vreg(47), 10, 0);
    a.vop3(0x101, 21, 0, vreg(21), vreg(48), 10, 0);
    a.vop1(0x01, 22, vreg(40), None);

    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop3(0x14A, 29, 0, iconst(60), iconst(44), vreg(29), 0);

    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop2(0x08, 48, vreg(54), 42, None); // cand_u = inv_d * u_num
    a.vop2(0x08, 49, vreg(54), 43, None); // cand_v = inv_d * v_num
    a.vop3(0x149, 56, 0, vreg(29), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(23), 0, 0);
    a.vop1(0x01, 23, vreg(55), None);
    a.vop1(0x01, 24, vreg(30), None);
    a.vop1(0x01, 25, vreg(31), None);
    a.vop3(0x300, 26, 0, iconst(0), vreg(48), 0, 0); // v_lshrrev_b64 v[26:27], 0, v[48:49]
    let latch = a.sopp(0x09, 0);
    a.patch_branch(latch, hdr);

    a.vop2(0x16, 56, iconst(3), 24, None); // v_lshrrev_b32 v56, 3, v24 (hit_inst >> 3)
    a.vop1(0x01, 57, iconst(0), None);
    a.vop3(0x2FF, 56, 0, iconst(6), vreg(56), 0, 0); // v_lshlrev_b64 v[56:57], 6, v[56:57]
    a.vop3(0x30F, 56, 106, 8, vreg(56), 0, 0); // v_add_co_u32 v56, vcc, s8, v56
    a.vop1(0x01, 57, 9, None); // v_mov_b32 v57, s9
    a.global_load(0x0F, 58, 56, 0x7D, 0); // global_load_dwordx3 v[58:60], v[56:57], off

    a.global_store(0x1C, 1, 23, 0, 32);
    a.global_store(0x1C, 1, 26, 0, 36);
    a.global_store(0x1C, 1, 27, 0, 40);
    a.global_store(0x1C, 1, 58, 0, 44);
    a.sopp(0x01, 0);

    let code = a.bytes();

    let opts = ShaderOptions { vgprs: 72, ..structures_compute_options() };
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate fspx bvh64 idioms");
    assert!(
        !compiled.uses_bvh64,
        "lifted FSPX bvh64 query must not fall back to SW bvh64"
    );
    spirv_val(&compiled.words).expect("FSPX bvh64 idioms SPIR-V must pass spirv-val");
}

#[test]
fn unlifted_bvh_intersect_errors_under_structures() {
    let mut a = Gfx10Asm::new();
    a.bvh64(40, 10, 2);
    a.sopp(0x01, 0);
    let code = a.bytes();

    let opts = ShaderOptions { vgprs: 48, ..structures_compute_options() };
    let err = translate_gfx10_to_spirv(&code, &opts).expect_err("unlifted bvh intersect under RayNodes::Structures must error");
    let message = err.to_string();
    assert!(message.contains("image_bvh64_intersect_ray") && message.contains("0x0"), "{message}");
}

#[test]
fn rq_paired_w64_callback_readfirstlane_does_not_leak_pending_batch() {
    let mut a = walk_inputs(&[32, 33, 34]);
    let body = |a: &mut Gfx10Asm| {
        a.vop2(0x25, 32, iconst(1), 32, None);
        a.vop1(0x02, 32, vreg(32), None);
    };
    walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64: true, body });
    a.vop1(0x02, 30, vreg(32), None);
    a.vop1(0x02, 31, vreg(23), None);
    a.sop2(0x00, 30, 30, 31, None);
    a.sop2(0x00, 30, 30, 32, None);
    a.vop1(0x01, 33, 30, None);
    for (v, offset) in [(33, 32), (24, 36), (23, 40), (26, 44), (27, 48), (28, 52), (32, 56)] {
        a.global_store(0x1C, 1, v, 0, offset);
    }
    a.sopp(0x01, 0);

    let mut opts = ShaderOptions { wave64: true, workgroup_size: [64, 1, 1], ..structures_compute_options() };
    opts.target.wave64 = crate::spirv::Wave64::Paired;
    let compiled = translate_gfx10_to_spirv(&a.bytes(), &opts)
        .expect("paired wave64 callback with trailing v_readfirstlane_b32 must translate");
    assert!(!compiled.uses_bvh64);
    spirv_val(&compiled.words)
        .expect("paired wave64 callback with trailing v_readfirstlane_b32 must pass spirv-val");
}

#[test]
fn rebased_tlas_checks_title_address_and_bounds_before_accel_convert() {
    let code = build_synthetic_bvh64_shader(false, false);
    let mut opts = structures_compute_options();
    opts.target.descriptors = crate::spirv::Descriptors::Indexed;
    opts.target.addresses = crate::spirv::Addresses::Rebased;
    let compiled = translate_gfx10_to_spirv(&code, &opts)
        .expect("translate lifted opaque bvh64 under Rebased + Indexed");
    let ops = spirv_opcodes(&compiled.words);
    let conv_pos = ops
        .iter()
        .position(|&op| op == OP_CONVERT_U_TO_ACCELERATION_STRUCTURE_KHR)
        .expect("expected OpConvertUToAccelerationStructureKHR");
    let before = &ops[..conv_pos];
    assert!(
        before.contains(&OP_I_NOT_EQUAL),
        "expected non-zero title TLAS check before OpConvertUToAccelerationStructureKHR"
    );
    assert!(
        before.contains(&OP_U_LESS_THAN_EQUAL),
        "expected Rebased arena bounds check before OpConvertUToAccelerationStructureKHR"
    );
    spirv_val(&compiled.words).expect("rebased lifted opaque bvh64 must pass spirv-val");
}

#[test]
fn null_tlas_counter_emits_guarded_atomic_add_and_validates() {
    let code = build_synthetic_bvh64_shader(false, false);
    for (descriptors, addresses) in [
        (crate::spirv::Descriptors::Raw, crate::spirv::Addresses::Identity),
        (crate::spirv::Descriptors::Indexed, crate::spirv::Addresses::Rebased),
    ] {
        let mut opts = structures_compute_options();
        opts.target.descriptors = descriptors;
        opts.target.addresses = addresses;
        let without = translate_gfx10_to_spirv(&code, &opts).expect("translate without counter");
        assert!(
            !spirv_opcodes(&without.words).contains(&OP_ATOMIC_I_ADD),
            "expected no atomic add when rq_null_tlas_counter is None"
        );

        opts.rq_null_tlas_counter = Some((1u64 << 37) - (20 << 20));
        let with = translate_gfx10_to_spirv(&code, &opts).expect("translate with counter");
        let ops = spirv_opcodes(&with.words);
        let init_pos = ops
            .iter()
            .position(|&op| op == OP_RAY_QUERY_INITIALIZE_KHR)
            .expect("expected OpRayQueryInitializeKHR");
        assert!(
            ops[..init_pos].contains(&OP_ATOMIC_I_ADD),
            "expected guarded OpAtomicIAdd for null-TLAS counter before OpRayQueryInitializeKHR"
        );
        spirv_val(&with.words).expect("null-TLAS counter shader must pass spirv-val");
    }
}

#[test]
fn a_switched_off_part_gates_its_rays_on_the_live_word() {
    const WORD: u64 = (1u64 << 37) - (20 << 20) + 64;
    let cases = [("no part", None, false), ("reflections", Some((WORD, 1u32 << 0)), true), ("shadows", Some((WORD, 1u32 << 2)), true)];
    let code = build_synthetic_bvh64_shader(false, false);
    for (name, part, gated) in cases {
        let opts = ShaderOptions { rq_part_off: part, ..structures_compute_options() };
        let words = translate_gfx10_to_spirv(&code, &opts).expect("translates").words;
        spirv_val(&words).unwrap_or_else(|e| panic!("case {name}: spirv-val: {e}"));
        let insts = spirv_insts(&words);
        let bit = part.map_or(u32::MAX, |(_, bit)| bit);
        let bit_ids: Vec<u32> = insts.iter().filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3 && a[2] == bit).map(|(_, a)| a[1]).collect();
        let zero_ids: Vec<u32> = insts.iter().filter(|(op, a)| *op == OP_CONSTANT && a.len() == 3 && a[2] == 0).map(|(_, a)| a[1]).collect();
        let masked: Vec<u32> = insts.iter().filter(|(op, a)| *op == OP_BITWISE_AND && a.len() == 4 && bit_ids.contains(&a[3])).map(|(_, a)| a[1]).collect();
        let on: Vec<u32> = insts
            .iter()
            .filter(|(op, a)| *op == OP_I_EQUAL && a.len() == 4 && masked.contains(&a[2]) && zero_ids.contains(&a[3]))
            .map(|(_, a)| a[1])
            .collect();
        let gates = insts.iter().any(|(op, a)| *op == OP_LOGICAL_AND && a.len() == 4 && (on.contains(&a[2]) || on.contains(&a[3])));
        assert_eq!(gates, gated, "case {name}");
    }
}

#[derive(Debug)]
struct TlasKeyCheck {
    query_idx: usize,
    base_lo_var: Option<u32>,
    base_lo_stores_before_load: usize,
    base_lo_select_stores_before_load: usize,
    base_hi_var: Option<u32>,
    base_hi_stores_before_load: usize,
    base_hi_select_stores_before_load: usize,
}

fn inspect_tlas_key_stores(words: &[u32]) -> Vec<TlasKeyCheck> {
    use std::collections::{HashMap, HashSet};

    let mut fn_vars: HashSet<u32> = HashSet::new();
    let mut defs: HashMap<u32, (u32, Vec<u32>, usize)> = HashMap::new();
    let mut stores: HashMap<u32, Vec<(usize, u32)>> = HashMap::new();
    let mut const_u32: HashMap<u32, u32> = HashMap::new();
    let mut converts: Vec<(usize, u32)> = Vec::new();

    for (idx, (op, args)) in spirv_ops(words).enumerate() {
        match (op, args) {
            (OP_CONSTANT, [_, id, value]) => { const_u32.insert(*id, *value); }
            (OP_VARIABLE, [_, id, SC_FUNCTION, ..]) => { fn_vars.insert(*id); }
            (OP_STORE, [ptr, value, ..]) => stores.entry(*ptr).or_default().push((idx, *value)),
            (OP_CONVERT_U_TO_ACCELERATION_STRUCTURE_KHR, [_, _, address, ..]) => converts.push((idx, *address)),
            (OP_LOAD | OP_PHI | OP_BITWISE_AND | OP_BITWISE_OR | OP_SHIFT_LEFT_LOGICAL | OP_U_CONVERT
            | OP_I_ADD | OP_BITCAST | OP_COMPOSITE_CONSTRUCT | OP_SELECT, [_, id, operands @ ..]) => {
                defs.insert(*id, (op, operands.to_vec(), idx));
            }
            _ => {}
        }
    }

    let unwrap_to_fn_var = |mut id: u32| -> Option<(u32, usize)> {
        for _ in 0..8 {
            let &(op, ref ops, def_idx) = defs.get(&id)?;
            match op {
                OP_LOAD => {
                    let ptr = ops[0];
                    return fn_vars.contains(&ptr).then_some((ptr, def_idx));
                }
                OP_U_CONVERT | OP_BITCAST | OP_BITWISE_AND => {
                    id = ops[0];
                }
                _ => return None,
            }
        }
        None
    };

    // When `mem2reg` promotes VGPR `Function` variables to SSA, trace the SSA value directly
    // (through `OpPhi` / `OpUConvert` / `OpBitcast` / `OpBitwiseAnd`) to verify it is non-zero
    // and whether it carries an `OpSelect` EXEC-masking write.
    let inspect_ssa_value = |root: u32| -> (bool, bool) {
        let mut stack = vec![root];
        let mut seen = HashSet::new();
        let mut has_nonzero = false;
        let mut has_select = false;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(&val) = const_u32.get(&id) {
                if val != 0 {
                    has_nonzero = true;
                }
                continue;
            }
            let Some(&(op, ref ops, _)) = defs.get(&id) else {
                // Non-constant external/parameter/load value (not literal 0).
                has_nonzero = true;
                continue;
            };
            match op {
                OP_SELECT => {
                    has_nonzero = true;
                    has_select = true;
                }
                OP_PHI => {
                    for w in ops.iter().step_by(2) {
                        stack.push(*w);
                    }
                }
                OP_U_CONVERT | OP_BITCAST | OP_BITWISE_AND => {
                    if let Some(&inner) = ops.first() {
                        stack.push(inner);
                    }
                }
                _ => {
                    has_nonzero = true;
                }
            }
        }
        (has_nonzero, has_select)
    };

    let count_nonzero_before = |var: u32, load_idx: usize| -> usize {
        stores
            .get(&var)
            .map_or(0, |s| {
                s.iter()
                    .filter(|&&(si, val)| si < load_idx && const_u32.get(&val) != Some(&0))
                    .count()
            })
    };
    let count_select_before = |var: u32, load_idx: usize| -> usize {
        stores.get(&var).map_or(0, |s| {
            s.iter()
                .filter(|&&(si, val)| {
                    si < load_idx && defs.get(&val).is_some_and(|d| d.0 == OP_SELECT)
                })
                .count()
        })
    };

    let mut out = Vec::with_capacity(converts.len());
    for (query_idx, &(_conv_idx, addr_id)) in converts.iter().enumerate() {
        let mut cur = addr_id;
        if let Some(&(OP_I_ADD, ref ops, _)) = defs.get(&cur) {
            for &cand in ops {
                if defs.get(&cand).is_some_and(|d| d.0 == OP_SHIFT_LEFT_LOGICAL) {
                    cur = cand;
                    break;
                }
            }
        }
        let shifted_va = match defs.get(&cur) {
            Some(&(OP_SHIFT_LEFT_LOGICAL, ref ops, _)) => ops[0],
            _ => cur,
        };
        let unpacked = match defs.get(&shifted_va) {
            Some(&(OP_BITCAST, ref ops, _)) => ops[0],
            _ => shifted_va,
        };
        let (lo_src, hi_src) = match defs.get(&unpacked) {
            Some(&(OP_COMPOSITE_CONSTRUCT, ref ops, _)) if ops.len() >= 2 => (ops[0], ops[1]),
            Some(&(OP_BITWISE_OR, ref ops, _)) => {
                let (a, b) = (ops[0], ops[1]);
                if defs.get(&b).is_some_and(|d| d.0 == OP_SHIFT_LEFT_LOGICAL) {
                    (a, defs[&b].1[0])
                } else if defs.get(&a).is_some_and(|d| d.0 == OP_SHIFT_LEFT_LOGICAL) {
                    (b, defs[&a].1[0])
                } else {
                    (a, b)
                }
            }
            _ => (unpacked, unpacked),
        };

        let (base_lo_var, base_lo_stores_before_load, base_lo_select_stores_before_load) =
            unwrap_to_fn_var(lo_src).map_or_else(
                || {
                    let (nz, sel) = inspect_ssa_value(lo_src);
                    (nz.then_some(lo_src), usize::from(nz), usize::from(sel))
                },
                |(v, li)| (Some(v), count_nonzero_before(v, li), count_select_before(v, li)),
            );
        let (base_hi_var, base_hi_stores_before_load, base_hi_select_stores_before_load) =
            unwrap_to_fn_var(hi_src).map_or_else(
                || {
                    let (nz, sel) = inspect_ssa_value(hi_src);
                    (nz.then_some(hi_src), usize::from(nz), usize::from(sel))
                },
                |(v, li)| (Some(v), count_nonzero_before(v, li), count_select_before(v, li)),
            );

        out.push(TlasKeyCheck {
            query_idx,
            base_lo_var,
            base_lo_stores_before_load,
            base_lo_select_stores_before_load,
            base_hi_var,
            base_hi_stores_before_load,
            base_hi_select_stores_before_load,
        });
    }
    out
}

#[test]
fn two_query_nvidia_shapes_keep_second_tlas_key_live() {
    let mut a = two_walk_inputs(20, 16);

    a.vop1(0x01, 26, 6, None);
    a.vop1(0x01, 27, 7, None);
    a.vop1(0x01, 22, iconst(1), None);
    a.vop1(0x01, 23, vreg(8), None);
    a.vop1(0x01, 24, iconst(0), None);
    a.vop1(0x01, 25, iconst(0), None);
    a.vop1(0x01, 29, iconst(0), None);
    a.vop1(0x01, 30, iconst(0), None);
    a.vop1(0x01, 31, iconst(0), None);
    a.vop1(0x01, 13, vreg(2), None);
    a.vop1(0x01, 14, vreg(3), None);
    a.vop1(0x01, 15, vreg(4), None);
    a.vop1(0x01, 16, vreg(5), None);
    a.vop1(0x01, 17, vreg(6), None);
    a.vop1(0x01, 18, vreg(7), None);
    a.vop1(0x01, 19, iconst(0), None);
    a.vop1(0x01, 20, iconst(0), None);
    a.vop1(0x01, 21, iconst(0), None);

    let q0_hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(26), 0, 0);
    a.vop3(0x30F, 10, 106, vreg(10), vreg(22), 0, 0);
    a.vop1(0x01, 12, vreg(23), None);
    a.bvh64(40, 10, 2);
    a.vop2(0x16, 44, iconst(3), 22, None);
    a.vop3(0x0C2, 10, 0, iconst(6), vreg(44), 0, 0);
    a.vop3(0x101, 30, 0, vreg(30), vreg(22), 10, 0);
    a.vop3(0x101, 31, 0, vreg(22), vreg(31), 10, 0);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 26, 0, vreg(26), vreg(47), 10, 0);
    a.vop3(0x101, 27, 0, vreg(27), vreg(48), 10, 0);
    a.vop1(0x01, 22, vreg(40), None);
    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop2(0x09, 51, iconst(0), 46, None);
    a.vop3(0x371, 52, 0, vreg(51), iconst(3), iconst(0), 0);
    a.vop2(0x1A, 53, iconst(2), 52, None);
    a.vop3(0x14A, 29, 0, iconst(60), vreg(53), vreg(29), 0);
    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop3(0x149, 56, 0, vreg(29), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(23), 0, 0);
    a.vop1(0x01, 23, vreg(55), None);
    a.vop1(0x01, 24, vreg(30), None);
    let q0_latch = a.sopp(0x09, 0);
    a.patch_branch(q0_latch, q0_hdr);

    a.global_store(0x1C, 1, 23, 0, 32);
    a.global_store(0x1C, 1, 24, 0, 36);

    a.vop3(0x0D5, 126, 0, iconst(0), vreg(0), 0, 0); // v_cmpx_ne_u32 exec, 0, v0
    a.vop1(0x01, 60, 20, None);
    a.vop1(0x01, 61, 21, None);
    a.vop1(0x01, 62, iconst(1), None);
    a.vop1(0x01, 63, vreg(8), None);
    a.vop1(0x01, 64, iconst(0), None);
    a.vop1(0x01, 65, iconst(0), None);
    a.vop1(0x01, 69, iconst(0), None);
    a.vop1(0x01, 70, iconst(0), None);
    a.vop1(0x01, 71, iconst(0), None);

    a.push(0xBF00_0000 | (iconst(0) << 8) | 4); // s_cmp_eq_u32 s4, 0
    let skip_q1 = a.sopp(0x05, 0); // s_cbranch_scc1 after_q1

    let barrier_loop = a.pos();
    a.push(0xBF00_0000 | (iconst(0) << 8) | 5); // s_cmp_eq_u32 s5, 0
    let barrier_back = a.sopp(0x04, 0); // s_cbranch_scc0 barrier_loop
    a.patch_branch(barrier_back, barrier_loop);

    let q1_hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(60), 0, 0);
    a.vop3(0x30F, 10, 106, vreg(10), vreg(62), 0, 0);
    a.vop1(0x01, 12, vreg(63), None);
    a.bvh64(40, 10, 16);
    a.vop2(0x16, 44, iconst(3), 62, None);
    a.vop3(0x0C2, 10, 0, iconst(6), vreg(44), 0, 0);
    a.vop3(0x101, 70, 0, vreg(70), vreg(62), 10, 0);
    a.vop3(0x101, 71, 0, vreg(62), vreg(71), 10, 0);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 60, 0, vreg(60), vreg(47), 10, 0);
    a.vop3(0x101, 61, 0, vreg(61), vreg(48), 10, 0);
    a.vop1(0x01, 62, vreg(40), None);
    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop2(0x09, 51, iconst(0), 46, None);
    a.vop3(0x371, 52, 0, vreg(51), iconst(3), iconst(0), 0);
    a.vop2(0x1A, 53, iconst(2), 52, None);
    a.vop3(0x14A, 69, 0, iconst(60), vreg(53), vreg(69), 0);
    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop3(0x149, 56, 0, vreg(69), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(63), 0, 0);
    a.vop1(0x01, 63, vreg(55), None);
    a.vop1(0x01, 64, vreg(70), None);
    let q1_latch = a.sopp(0x09, 0);
    a.patch_branch(q1_latch, q1_hdr);

    a.global_store(0x1C, 1, 63, 0, 44);
    a.global_store(0x1C, 1, 64, 0, 48);

    let after_q1 = a.pos();
    a.patch_branch(skip_q1, after_q1);
    a.sopp(0x01, 0);

    let code = a.bytes();
    let mut opts = ShaderOptions {
        vgprs: 80,
        user_sgpr_count: 20,
        ..structures_compute_options()
    };
    opts.target.nvidia_shapes = true;
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate two-query shader");
    assert!(!compiled.uses_bvh64);
    spirv_val(&compiled.words).expect("two-query SPIR-V must pass spirv-val");
    let checks = inspect_tlas_key_stores(&compiled.words);
    assert_eq!(checks.len(), 2, "expected 2 OpConvertUToAccelerationStructureKHR");
    for c in &checks {
        assert!(
            c.base_lo_var.is_some() && c.base_lo_stores_before_load > 0,
            "Q{}: TLAS base_lo var {:?} missing OpStore before OpLoad ({c:?})",
            c.query_idx,
            c.base_lo_var
        );
        assert!(
            c.base_hi_var.is_some() && c.base_hi_stores_before_load > 0,
            "Q{}: TLAS base_hi var {:?} missing OpStore before OpLoad ({c:?})",
            c.query_idx,
            c.base_hi_var
        );
    }
    assert!(
        checks[1].base_lo_select_stores_before_load > 0
            && checks[1].base_hi_select_stores_before_load > 0,
        "Q1: narrowed-EXEC TLAS key write lost OpSelect masking (missing compute_vgpr_inactive_obs rq hook?): {:?}",
        checks[1]
    );
}

#[test]
fn paired_coop_barrier_ray_query_refuses_cleanly() {
    let base = build_synthetic_bvh64_shader(true, true);

    let bypass_tail: &[u32] = &[
        0x7DA8_0088, // v_cmpx_gt_u32 exec, 8, v0
        0xBF88_0001, // s_cbranch_execz +1 -> skip B1 to B2
        0xBF8A_0000, // B1: s_barrier
        0xBF8A_0000, // B2: s_barrier
        0xBF81_0000, // s_endpgm
    ];
    let vcc_tail: &[u32] = &[
        0x7D88_0088, // v_cmp_gt_u32 vcc, 8, v0
        0xBF86_0001, // s_cbranch_vccz +1 -> skip s_barrier
        0xBF8A_0000, // s_barrier
        0xBF81_0000, // s_endpgm
    ];

    let mut opts = structures_compute_options();
    opts.wave64 = true;
    opts.target.wave64 = crate::spirv::Wave64::Paired;
    opts.target.nvidia_shapes = true;
    for (pattern, tail, barrier) in [
        ("ballot", &[0xBF81_0000][..], false),
        ("bypass", bypass_tail, true),
        ("vcc", vcc_tail, true),
    ] {
        let mut code = base[..base.len() - 4].to_vec();
        code.extend(tail.iter().flat_map(|w| w.to_le_bytes()));
        for wg in [[64, 1, 1], [128, 1, 1]] {
            opts.workgroup_size = wg;
            let result = translate_gfx10_to_spirv(&code, &opts);
            if barrier {
                let err = result.expect_err("cooperative barrier with paired ray query");
                assert!(matches!(err, crate::spirv::SpirvError::Lowering(_)), "{pattern} wg={wg:?}: {err:?}");
            } else {
                let compiled = result.unwrap_or_else(|e| panic!("paired callback wg={wg:?}: {e}"));
                assert!(!compiled.uses_bvh64);
                spirv_val(&compiled.words).unwrap_or_else(|e| panic!("paired callback wg={wg:?}: {e}"));
            }
        }
    }
}

#[test]
fn merged_post_loop_single_phi_lifts_and_validates() {
    let mut a = two_walk_inputs(28, 24);

    a.sop2(0x0E, 30, 30, iconst(1), None); // s_and_b32 s30, s30, 1 (sets scc)
    let br_q1 = a.sopp(0x04, 0); // s_cbranch_scc0 q1

    walk(&mut a, 2, 6, [24, 25], Accept::Closest);
    a.vop1(0x01, 60, 6, None); // v60 = tlas0_shr8_lo
    a.vop1(0x01, 61, 7, None);
    let br_merge = a.sopp(0x02, 0); // s_branch merge

    let q1_pos = a.pos();
    a.patch_branch(br_q1, q1_pos);
    walk(&mut a, 24, 28, [24, 25], Accept::Closest);
    a.vop1(0x01, 60, 28, None); // v60 = tlas1_shr8_lo
    a.vop1(0x01, 61, 29, None);

    let merge_pos = a.pos();
    a.patch_branch(br_merge, merge_pos);
    instance_address_from_copy(&mut a, 24);
    a.global_load(0x0C, 70, 64, 0x7D, 48); // InstanceId
    a.global_load(0x0C, 71, 64, 0x7D, 52); // InstanceContribution
    a.global_load(0x0C, 72, 64, 0x7D, 112); // InstanceIndex
    a.global_load(0x0C, 73, 64, 0x7D, 60); // BlasBase (dead)
    triangle_address(&mut a);
    a.global_load(0x0C, 75, 68, 0x7D, 48); // GeometryIndexShl8
    a.global_store(0x1C, 1, 70, 0, 32);
    a.global_store(0x1C, 1, 71, 0, 36);
    a.global_store(0x1C, 1, 72, 0, 40);
    a.global_store(0x1C, 1, 75, 0, 44);
    a.sopp(0x01, 0); // s_endpgm

    let code = a.bytes();

    let mut opts = structures_compute_options();
    opts.vgprs = 80;
    opts.target.nvidia_shapes = true;
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate merged single-PHI");
    assert!(!compiled.uses_bvh64);
    spirv_val(&compiled.words).expect("spirv-val merged single-PHI");
}

#[test]
fn merged_post_loop_cascaded_phi_lifts_and_validates() {
    let mut a = two_walk_inputs(28, 24);

    a.sop1(0x03, 32, 126, None); // s_mov_b32 s32, exec_lo
    walk(&mut a, 2, 6, [24, 25], Accept::Closest);
    a.sop2(0x10, 126, 126, 32, None); // s_or_b32 exec_lo, exec_lo, s32
    a.vop1(0x01, 60, 6, None);
    a.vop1(0x01, 61, 7, None);
    a.sop2(0x0E, 30, 30, iconst(1), None);
    let br_m2 = a.sopp(0x04, 0); // s_cbranch_scc0 B_m2 (direct Q0 edge)

    a.sop2(0x0E, 31, 31, iconst(1), None);
    let br_m1 = a.sopp(0x04, 0); // s_cbranch_scc0 B_m1 (second Q0 edge)

    walk(&mut a, 24, 28, [24, 25], Accept::Closest);
    a.sop2(0x10, 126, 126, 32, None); // s_or_b32 exec_lo, exec_lo, s32
    a.vop1(0x01, 60, 28, None);
    a.vop1(0x01, 61, 29, None);

    let m1_pos = a.pos();
    a.patch_branch(br_m1, m1_pos);
    a.vop1(0x01, 24, vreg(24), None); // keep B_m1 non-empty

    let m2_pos = a.pos();
    a.patch_branch(br_m2, m2_pos);
    instance_address_from_copy(&mut a, 24);
    a.global_load(0x0C, 70, 64, 0x7D, 48); // InstanceId
    a.global_store(0x1C, 1, 70, 0, 32);
    a.sopp(0x01, 0);

    let code = a.bytes();

    let mut opts = structures_compute_options();
    opts.vgprs = 80;
    opts.target.nvidia_shapes = true;
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate cascaded-PHI");
    assert!(!compiled.uses_bvh64);
    spirv_val(&compiled.words).expect("spirv-val cascaded-PHI");
}

/// Loads InstanceId for the hit in `hit_inst_v` of the walk over the TLAS whose `>> 8`
/// is in `shr8_s`, and stores it at `store_off`.
fn emit_instance_id_load(a: &mut Gfx10Asm, shr8_s: u32, hit_inst_v: u32, store_off: u32) {
    a.vop1(0x01, 60, shr8_s, None);
    a.vop1(0x01, 61, shr8_s + 1, None);
    instance_address_from_copy(a, hit_inst_v);
    a.global_load(0x0C, 70, 64, 0x7D, 48);
    a.global_store(0x1C, 1, 70, 0, store_off);
}

#[test]
fn a_second_walk_preserves_a_first_hit_that_still_has_a_reader() {
    for loads_between in [true, false] {
        let mut a = two_walk_inputs(28, 24);
        walk(&mut a, 2, 6, [24, 25], Accept::Closest);
        if loads_between {
            emit_instance_id_load(&mut a, 6, 24, 32);
        }
        walk(&mut a, 24, 28, [32, 33], Accept::Closest);
        if !loads_between {
            emit_instance_id_load(&mut a, 6, 24, 32);
        }
        emit_instance_id_load(&mut a, 28, 32, 36);
        a.sopp(0x01, 0);

        let code = a.bytes();
        let mut opts = structures_compute_options();
        opts.vgprs = 80;
        let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate two walks");
        spirv_val(&compiled.words).expect("spirv-val two walks");
        let mut starts = Vec::new();
        let mut reads = Vec::new();
        for (op, args) in spirv_insts(&compiled.words) {
            match op {
                OP_RAY_QUERY_INITIALIZE_KHR => starts.push(args[0]),
                OP_RAY_QUERY_GET_INTERSECTION_INSTANCE_CUSTOM_INDEX_KHR => reads.push(args[2]),
                _ => {}
            }
        }
        assert_eq!(starts.len(), 2);
        assert_eq!(reads, starts);
        if !loads_between {
            assert_ne!(starts[0], starts[1]);
        }
    }
}

fn post_hit_program() -> Gfx10Asm {
    let mut a = walk_inputs(&[]);
    walk(&mut a, 2, 6, [24, 25], Accept::Closest);
    a
}

const MASKED_TLAS: [u32; 2] = [8, 9];

fn instance_address(a: &mut Gfx10Asm, hit_inst_v: u32, [tlas_lo, tlas_hi]: [u32; 2]) {
    a.vop2(0x16, 62, iconst(3), hit_inst_v, None);
    a.vop1(0x01, 63, iconst(0), None);
    a.vop3(0x2FF, 62, 0, iconst(6), vreg(62), 0, 0);
    a.vop3(0x30F, 64, 106, tlas_lo, vreg(62), 0, 0);
    a.vop1(0x01, 65, tlas_hi, None);
}

fn instance_address_from_copy(a: &mut Gfx10Asm, hit_inst_v: u32) {
    a.vop3(0x2FF, 60, 0, iconst(8), vreg(60), 0, 0);
    a.vop2(0x1B, 60, 0xFF, 60, Some(0xFFFF_FF00));
    instance_address(a, hit_inst_v, [vreg(60), vreg(61)]);
}

fn triangle_address(a: &mut Gfx10Asm) {
    a.vop1(0x01, 74, iconst(0), None);
    a.vop3(0x2FF, 66, 0, iconst(8), vreg(73), 0, 0);
    a.vop2(0x16, 68, iconst(3), 25, None);
    a.vop1(0x01, 69, iconst(0), None);
    a.vop3(0x2FF, 68, 0, iconst(6), vreg(68), 0, 0);
    a.vop3(0x30F, 68, 106, vreg(66), vreg(68), 0, 0);
    a.vop1(0x01, 69, vreg(67), None);
}

fn two_walk_inputs(shr8_s: u32, tlas_s: u32) -> Gfx10Asm {
    let mut a = Gfx10Asm::new();
    a.sop2(0x21, 6, 2, iconst(8), None);
    a.sop2(0x21, shr8_s, tlas_s, iconst(8), None);
    a.vop2(0x1A, 1, iconst(8), 0, None);
    a.global_load(0x0E, 2, 1, 0, 0);
    a.global_load(0x0E, 6, 1, 0, 16);
    a
}

fn full_exec_post_hit_program() -> Gfx10Asm {
    let mut a = post_hit_program();
    a.sop1(0x03, 126, 0xFF, Some(u32::MAX));
    a
}

fn overwrite_where_v1(a: &mut Gfx10Asm, v: u32, k: u32) {
    a.sop1(0x03, 36, 126, None);
    a.vop3(0x0D5, 126, 0, iconst(0), vreg(1), 0, 0);
    a.vop1(0x01, v, iconst(k), None);
    a.sop2(0x10, 126, 126, 36, None);
}

#[track_caller]
fn assert_refused_load(mut a: Gfx10Asm, op: u32, dst: u32, addr: u32, offset: u32) {
    a.global_load(op, dst, addr, 0x7D, offset);
    a.global_store(0x1C, 1, dst, 0, 32);
    a.sopp(0x01, 0);
    let code = a.bytes();
    let mut opts = structures_compute_options();
    opts.vgprs = 84;
    let id = format!("{:08x}", crate::spirv::program_id(&code));
    let err = translate_gfx10_to_spirv(&code, &opts).unwrap_err();
    assert!(matches!(&err, crate::spirv::SpirvError::Lowering(msg) if msg.contains(&id)), "{err}");
}

#[test]
fn zero_shift_64_copy_preserves_inst_addr_and_validates() {
    let mut a = post_hit_program();

    instance_address(&mut a, 24, MASKED_TLAS);
    a.vop3(0x300, 66, 0, iconst(0), vreg(64), 0, 0);
    a.global_load(0x0F, 76, 66, 0x7D, 0); // ObjToWorldRow(0) via zero-shift copy
    a.global_store(0x1C, 1, 76, 0, 32);
    a.sopp(0x01, 0);

    let code = a.bytes();

    let mut opts = structures_compute_options();
    opts.vgprs = 84;
    let compiled = translate_gfx10_to_spirv(&code, &opts).expect("translate zero-shift copy");
    assert!(!compiled.uses_bvh64);
    spirv_val(&compiled.words).expect("spirv-val zero-shift copy");
}

#[test]
fn invalid_instance_offsets_refuse_translation() {
    for (op, dst, offset) in [(0x0c, 70, 96), (0x0e, 76, 0x1ffc)] {
        let mut a = post_hit_program();
        instance_address(&mut a, 24, MASKED_TLAS);
        assert_refused_load(a, op, dst, 64, offset);
    }
}

#[test]
fn unhandled_mul_op_on_inst_addr_taints_and_refuses_translation() {
    let mut a = post_hit_program();

    a.vop3(0x169, 64, 0, vreg(24), iconst(3), 0, 0);
    a.vop1(0x01, 65, 9, None);
    assert_refused_load(a, 0x0c, 70, 64, 0);
}

#[test]
fn peeled_lookup_fact_preserves_excluded_arms_at_load() {
    let mut a = full_exec_post_hit_program();

    a.vop1(0x01, 64, iconst(42), None);
    a.vop1(0x01, 65, 9, None);
    a.sop1(0x03, 34, 126, None); // s_mov_b32 s34, exec_lo
    a.vop3(0x0D5, 126, 0, iconst(0), vreg(0), 0, 0); // v_cmpx_ne_u32 exec, 0, v0
    let skip_then = a.sopp(0x08, 0); // s_cbranch_execz B_merge

    a.vop2(0x16, 62, iconst(3), 24, None);
    a.vop1(0x01, 63, iconst(0), None);
    a.vop3(0x2FF, 62, 0, iconst(6), vreg(62), 0, 0);
    a.vop3(0x30F, 64, 106, 8, vreg(62), 0, 0);

    let merge = a.pos();
    a.patch_branch(skip_then, merge);
    a.sop2(0x10, 126, 126, 34, None); // s_or_b32 exec_lo, exec_lo, s34

    overwrite_where_v1(&mut a, 64, 3);

    assert_refused_load(a, 0x0c, 70, 64, 48);
}

#[test]
fn guarded_tainted_phi_arm_with_non_hit_arm_refuses_translation() {
    let mut a = full_exec_post_hit_program();

    a.vop1(0x01, 64, 8, None);
    a.vop1(0x01, 65, 9, None);
    a.sop1(0x03, 34, 126, None); // s_mov_b32 s34, exec_lo
    a.vop3(0x0D5, 126, 0, iconst(0), vreg(0), 0, 0); // v_cmpx_ne_u32 exec, 0, v0
    let skip_taint = a.sopp(0x08, 0); // s_cbranch_execz B_merge

    a.vop3(0x169, 64, 0, vreg(24), iconst(3), 0, 0); // v_mul_lo_u32 v64, v24, 3 -> Tainted

    let merge = a.pos();
    a.patch_branch(skip_taint, merge);
    a.sop2(0x10, 126, 126, 34, None); // s_or_b32 exec_lo, exec_lo, s34

    assert_refused_load(a, 0x0c, 70, 64, 0);
}

#[test]
fn peeled_cndmask_with_unknown_nonzero_arm_taints_and_refuses() {
    let mut a = full_exec_post_hit_program();

    a.vop1(0x01, 64, vreg(24), None);
    overwrite_where_v1(&mut a, 64, 3);

    a.vop1(0x01, 60, iconst(42), None);
    a.vop3(0x0C5, 38, 0, iconst(0), vreg(0), 0, 0); // v_cmp_ne_u32 s38, 0, v0
    a.vop3(0x101, 66, 0, vreg(64), vreg(60), 38, 0);
    a.vop1(0x01, 67, 9, None);

    assert_refused_load(a, 0x0c, 70, 66, 0);
}

#[test]
fn peeled_writelane_old_dst_hit_origin_taints_and_refuses() {
    let mut a = full_exec_post_hit_program();

    a.vop1(0x01, 66, vreg(24), None);
    overwrite_where_v1(&mut a, 66, 3);

    a.vop3(0x361, 66, 0, 8, iconst(0), 0, 0); // v_writelane_b32 v66, s8, 0
    a.vop1(0x01, 67, 9, None);

    assert_refused_load(a, 0x0c, 70, 66, 0);
}

fn build_looped_synthetic_bvh64_shader() -> Vec<u8> {
    let mut a = walk_inputs(&[]);

    a.vop1(0x01, 13, vreg(2), None); // origin.x (carried into outer loop, rewritten at bottom)
    a.vop1(0x01, 14, vreg(3), None); // origin.y
    a.vop1(0x01, 15, vreg(4), None); // origin.z
    a.vop1(0x01, 16, vreg(5), None); // dir.x
    a.vop1(0x01, 17, vreg(6), None); // dir.y
    a.vop1(0x01, 18, vreg(7), None); // dir.z
    a.vop1(0x01, 19, iconst(0), None);
    a.vop1(0x01, 33, iconst(0), None);
    a.vop1(0x01, 34, iconst(0), None);
    a.vop1(0x01, 35, 0xFF, Some(0xFE));
    a.sop1(0x03, 22, iconst(2), None); // s_mov_b32 s22, 2

    let outer_hdr = a.pos();
    a.vop1(0x01, 20, 6, None); // cur_base_lo = s6
    a.vop1(0x01, 21, 7, None); // cur_base_hi = s7
    a.vop1(0x01, 22, iconst(1), None); // cur_node = 1
    a.vop1(0x01, 23, vreg(8), None); // tmax = v8
    a.vop1(0x01, 24, iconst(0), None);
    a.vop1(0x01, 25, iconst(0), None);
    a.vop1(0x01, 26, iconst(0), None);
    a.vop1(0x01, 27, iconst(0), None);
    a.vop1(0x01, 28, 0xFF, Some(0xFF));
    a.vop1(0x01, 29, iconst(0), None);
    a.vop1(0x01, 30, iconst(0), None);
    a.vop1(0x01, 31, iconst(0), None);
    a.vop1(0x01, 32, iconst(0), None);

    let hdr = a.pos();
    a.vop3(0x2FF, 10, 0, iconst(5), vreg(20), 0, 0); // v_lshlrev_b64 v[10:11], 5, v[20:21]
    a.vop3(0x30F, 10, 106, vreg(10), vreg(22), 0, 0); // v_add_co_u32 v10, vcc, v10, v22
    a.vop1(0x01, 12, vreg(23), None); // v12 = tmax
    a.bvh64(40, 10, 2); // image_bvh64_intersect_ray v[40:43], v[10:21], s[0:7]

    a.vop2(0x16, 44, iconst(3), 22, None);
    a.vop3(0x0C2, 10, 0, iconst(6), vreg(44), 0, 0);
    a.vop3(0x101, 30, 0, vreg(30), vreg(22), 10, 0);
    a.vop3(0x101, 31, 0, vreg(22), vreg(31), 10, 0);
    a.global_load(0x0E, 46, 10, 0x7D, 0);
    a.vop3(0x101, 20, 0, vreg(20), vreg(47), 10, 0);
    a.vop3(0x101, 21, 0, vreg(21), vreg(48), 10, 0);
    a.vop1(0x01, 22, vreg(40), None);

    a.vop2(0x1B, 50, 0xFF, 46, Some(0xFF00_0000));
    a.vop2(0x09, 51, iconst(0), 46, None);
    a.vop3(0x371, 52, 0, vreg(51), iconst(3), iconst(0), 0);
    a.vop2(0x1A, 53, iconst(2), 52, None);
    a.vop3(0x14A, 29, 0, iconst(60), vreg(53), vreg(29), 0);

    a.vop1(0x2A, 54, vreg(41), None);
    a.vop2(0x08, 55, vreg(54), 40, None);
    a.vop3(0x149, 56, 0, vreg(29), iconst(2), iconst(2), 0);
    a.vop3(0x004, 12, 0, iconst(0), vreg(55), 0, 0);
    a.vop3(0x001, 14, 0, vreg(55), vreg(23), 0, 0);
    a.vop2(0x08, 57, vreg(54), 42, None);
    a.vop2(0x08, 58, vreg(54), 43, None);
    a.vop3(0x001, 16, 0, iconst(0), vreg(54), 0, 0);
    a.vop3_lit(0x101, 59, 0, 0xFF, vreg(35), 16, 0xFF);
    a.vop2(0x1D, 60, vreg(59), 56, None);

    a.vop1(0x01, 23, vreg(55), None);
    a.vop1(0x01, 24, vreg(30), None);
    a.vop1(0x01, 25, vreg(31), None);
    a.vop1(0x01, 26, vreg(57), None);
    a.vop1(0x01, 27, vreg(58), None);
    a.vop1(0x01, 28, vreg(60), None);

    let latch = a.sopp(0x09, 0); // s_cbranch_execnz hdr
    a.patch_branch(latch, hdr);

    a.global_store(0x1C, 1, 24, 0, 32);
    a.global_store(0x1C, 1, 23, 0, 36);
    // Overwrite origin.x unconditionally for the next outer iteration without reading it here.
    a.vop1(0x01, 13, vreg(23), None);
    a.sop2(0x01, 22, 22, iconst(1), None); // s_sub_u32 s22, s22, 1
    a.sopc(0x07, 22, iconst(0), None); // s_cmp_lg_u32 s22, 0
    let outer_latch = a.sopp(0x05, 0); // s_cbranch_scc1 outer_hdr
    a.patch_branch(outer_latch, outer_hdr);

    a.sopp(0x01, 0); // s_endpgm
    a.bytes()
}

#[test]
fn enclosing_loop_preserves_lifted_ray_query_vgpr_inputs() {
    let code = build_looped_synthetic_bvh64_shader();
    for nvidia_shapes in [false, true] {
        let mut opts = structures_compute_options();
        opts.target.nvidia_shapes = nvidia_shapes;
        let compiled = translate_gfx10_to_spirv(&code, &opts)
            .expect("translate looped lifted bvh64 shader");
        spirv_val(&compiled.words).expect("looped lifted bvh64 shader must pass spirv-val");

        let ins = spirv_insts(&compiled.words);
        let defs: HashMap<u32, (u32, &[u32])> = ins
            .iter()
            .filter_map(|(op, o)| match *op {
                OP_UNDEF | OP_LOAD | OP_PHI | OP_SELECT | OP_BITCAST | OP_COMPOSITE_CONSTRUCT
                    if o.len() >= 2 =>
                {
                    Some((o[1], (*op, *o)))
                }
                _ => None,
            })
            .collect();
        let origin_vec = ins
            .iter()
            .find(|(op, _)| *op == OP_RAY_QUERY_INITIALIZE_KHR)
            .and_then(|(_, o)| o.get(4))
            .copied()
            .expect("expected OpRayQueryInitializeKHR");
        let &(op_cc, cc_ops) = defs.get(&origin_vec).expect("origin vec def");
        assert_eq!(op_cc, OP_COMPOSITE_CONSTRUCT);
        let &(op_bc, bc_ops) = defs.get(&cc_ops[2]).expect("origin.x bitcast def");
        assert_eq!(op_bc, OP_BITCAST);
        match defs.get(&bc_ops[2]).copied() {
            Some((OP_LOAD, ld_ops)) => {
                let orig_x_var = ld_ops[2];
                let undef_stores = ins
                    .iter()
                    .filter(|(op, o)| {
                        *op == OP_STORE
                            && o.len() >= 2
                            && o[0] == orig_x_var
                            && defs.get(&o[1]).is_some_and(|&(dop, _)| dop == OP_UNDEF)
                    })
                    .count();
                assert_eq!(
                    undef_stores, 0,
                    "nvidia_shapes={nvidia_shapes}: clobber_dead_loop_vgprs stored OpUndef into live origin.x var %{orig_x_var}"
                );
            }
            _ => {
                // Promoted to SSA on NVIDIA: verify no OpUndef flows into origin.x through Phis/Selects.
                let mut stack = vec![bc_ops[2]];
                let mut seen = std::collections::HashSet::new();
                while let Some(id) = stack.pop() {
                    if !seen.insert(id) {
                        continue;
                    }
                    if let Some(&(dop, dops)) = defs.get(&id) {
                        assert_ne!(
                            dop, OP_UNDEF,
                            "nvidia_shapes={nvidia_shapes}: clobber_dead_loop_vgprs fed OpUndef into live origin.x SSA value %{id}"
                        );
                        match dop {
                            OP_PHI => {
                                for &v in dops[2..].iter().step_by(2) {
                                    stack.push(v);
                                }
                            }
                            OP_SELECT if dops.len() >= 5 => {
                                stack.push(dops[3]);
                                stack.push(dops[4]);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}

/// Returns `(header_phi_count, header_undef_phi_inputs)` for the
/// `OpRayQueryProceedKHR` callback loop in `words`.
fn proceed_loop_header_phis(words: &[u32]) -> (usize, usize) {
    let ins = spirv_insts(words);
    let undef_ids: HashSet<u32> = ins
        .iter()
        .filter(|&&(op, o)| op == OP_UNDEF && o.len() >= 2)
        .map(|&(_, o)| o[1])
        .collect();
    let mut cur_block = 0u32;
    let mut active_hdr = None;
    let mut loop_hdr_for_proceed = None;
    let mut block_phis: HashMap<u32, Vec<usize>> = HashMap::new();
    for &(op, o) in &ins {
        match op {
            OP_LABEL if !o.is_empty() => cur_block = o[0],
            OP_LOOP_MERGE => active_hdr = Some(cur_block),
            OP_RAY_QUERY_PROCEED_KHR => {
                if loop_hdr_for_proceed.is_none() {
                    loop_hdr_for_proceed = active_hdr;
                }
            }
            OP_PHI if o.len() >= 2 => {
                let undefs = o[2..]
                    .iter()
                    .step_by(2)
                    .filter(|id| undef_ids.contains(id))
                    .count();
                block_phis.entry(cur_block).or_default().push(undefs);
            }
            _ => {}
        }
    }
    let hdr = loop_hdr_for_proceed.expect("expected OpRayQueryProceedKHR inside loop");
    let phis = block_phis.get(&hdr).map(Vec::as_slice).unwrap_or(&[]);
    (phis.len(), phis.iter().sum())
}

#[test]
fn callback_loop_clobbers_dead_scratch_and_deduped_accumulators_on_amd_only() {
    let code = build_synthetic_bvh64_callback_cand_attrs_shader(false);
    for nvidia_shapes in [false, true] {
        let mut opts = structures_compute_options();
        opts.target.nvidia_shapes = nvidia_shapes;
        let compiled =
            translate_gfx10_to_spirv(&code, &opts).expect("translate callback candidate attrs");
        assert!(!compiled.uses_bvh64);
        spirv_val(&compiled.words).expect("spirv-val callback candidate attrs");
        let (hdr_phis, undef_inputs) = proceed_loop_header_phis(&compiled.words);
        // `commit_candidate_attrs` writes 15 dead scratch VGPRs (v80..v94) plus accumulator v32.
        // Clobbering them before `loop_hdr` and at `loop_cont` keeps `loop_hdr` free of their phis.
        assert!(
            hdr_phis <= 8,
            "nvidia_shapes={nvidia_shapes}: expected <= 8 loop-header phis across Proceed(), got {hdr_phis}"
        );
        if nvidia_shapes {
            assert_eq!(
                undef_inputs, 0,
                "nvidia_shapes=true must zero-clobber rather than feed OpUndef into loop-header phis"
            );
        }
    }
}

fn callback_writes_dead_v80(a: &mut Gfx10Asm) {
    a.vop1(0x01, 80, iconst(7), None); // dead scratch VGPR v80, unconditionally written
    a.vop2(0x25, 32, iconst(1), 32, None);
    a.vop3_lit(0x006, 20, 0, vreg(57), 0xFF, 0, 0.3f32.to_bits());
    commit_where(a, 20);
}

fn callback_widens_exec(a: &mut Gfx10Asm) {
    a.sop1(0x03, 126, 0xFF, Some(u32::MAX)); // s_mov_b32 exec_lo, -1
    a.vop1(0x01, 80, iconst(7), None); // dead scratch VGPR v80
    a.vop2(0x25, 32, iconst(1), 32, None);
    a.vop3_lit(0x006, 20, 0, vreg(57), 0xFF, 0, 0.3f32.to_bits());
    commit_where(a, 20);
}

fn callback_cond_write_then_read_v80(a: &mut Gfx10Asm) {
    // Narrow EXEC, conditionally write v80, restore EXEC, then read v80 into accumulator v32.
    a.vop3(0x0C5, 22, 0, iconst(0), vreg(57), 0, 0); // v_cmp_ne_u32 s22, 0, v57
    a.sop1(0x3c, 24, 22, None); // s_and_saveexec_b32 s24, s22
    a.vop1(0x01, 80, iconst(7), None); // v80 written only on narrowed lanes
    a.sop1(0x03, 126, 24, None); // s_mov_b32 exec_lo, s24
    a.vop2(0x25, 32, vreg(80), 32, None); // reads v80 on all callback lanes (uninit on skipped lanes)
    a.vop3_lit(0x006, 20, 0, vreg(57), 0xFF, 0, 0.3f32.to_bits());
    commit_where(a, 20);
}

#[test]
fn callback_clobber_guards_block_exec_widening_and_uninit_reads() {
    let build = |body: fn(&mut Gfx10Asm)| {
        let mut a = walk_inputs(&[32, 80]);
        walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64: false, body });
        a.global_store(0x1C, 1, 24, 0, 32);
        a.global_store(0x1C, 1, 32, 0, 36);
        a.sopp(0x01, 0);
        a.bytes()
    };

    let mut opts = structures_compute_options();
    opts.vgprs = 96;

    let normal =
        translate_gfx10_to_spirv(&build(callback_writes_dead_v80), &opts).expect("normal");
    let widened = translate_gfx10_to_spirv(&build(callback_widens_exec), &opts).expect("widened");
    let cond_rw =
        translate_gfx10_to_spirv(&build(callback_cond_write_then_read_v80), &opts).expect("cond_rw");

    for (label, c) in [("normal", &normal), ("widened", &widened), ("cond_rw", &cond_rw)] {
        assert!(!c.uses_bvh64, "{label}");
        spirv_val(&c.words).unwrap_or_else(|e| panic!("{label}: spirv-val failed: {e}"));
    }

    let (normal_phis, _) = proceed_loop_header_phis(&normal.words);
    let (widened_phis, _) = proceed_loop_header_phis(&widened.words);
    let (cond_phis, _) = proceed_loop_header_phis(&cond_rw.words);

    assert!(
        widened_phis > normal_phis,
        "exec widening must keep callback-written VGPRs live at loop_hdr (widened={widened_phis} vs normal={normal_phis})"
    );
    assert!(
        cond_phis > normal_phis,
        "conditionally written VGPR read after EXEC restore must stay live at loop_hdr (cond={cond_phis} vs normal={normal_phis})"
    );
}

/// Loads a word through scalars, as a word of the instance the wave is in, and skips a write by it.
fn callback_branches_on_the_instance(a: &mut Gfx10Asm) {
    a.vop1(0x01, 80, 4, None);
    a.vop1(0x01, 81, 5, None);
    a.global_load(0x0C, 82, 80, 0x7D, 52);
    skip_an_add_where_v_is_not_s4(a, 82);
}

/// The same with a barycentric, which differs by lane on the console too.
fn callback_branches_if_any_lane(a: &mut Gfx10Asm) {
    skip_an_add_where_v_is_not_s4(a, 57);
}

fn skip_an_add_where_v_is_not_s4(a: &mut Gfx10Asm, v: u32) {
    a.vop3(0x0C5, 20, 0, 4, vreg(v), 0, 0); // v_cmp_ne_u32 s20, s4, v
    a.sop2(0x0E, 106, 126, 20, None); // s_and_b32 vcc_lo, exec_lo, s20
    let skip = a.sopp(0x07, 0); // s_cbranch_vccnz
    a.vop2(0x25, 32, iconst(1), 32, None);
    let after = a.pos();
    a.patch_branch(skip, after);
    a.vop3_lit(0x006, 20, 0, vreg(57), 0xFF, 0, 0.3f32.to_bits());
    commit_where(a, 20);
}

/// The lanes of a console's wave are in one instance at a time, those of a host's query each in their own: one lane on
/// another instance must not send the whole wave past a test of the instance.
#[test]
fn each_lane_takes_a_branch_on_the_instance_by_its_own_candidate() {
    let build = |body: fn(&mut Gfx10Asm)| {
        let mut a = walk_inputs(&[32]);
        walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64: false, body });
        a.global_store(0x1C, 1, 24, 0, 32);
        a.global_store(0x1C, 1, 32, 0, 36);
        a.sopp(0x01, 0);
        a.bytes()
    };
    for (body, lanes) in [(callback_branches_on_the_instance as fn(&mut Gfx10Asm), 1), (callback_branches_if_any_lane, 0)] {
        let code = build(body);
        let cfg = Cfg::build(&code, false, 0).expect("cfg");
        let plan = analyze(&cfg, false);
        let callback = plan.query_list[0].callback.as_ref().expect("callback");
        let CallbackBody::Blocks { sub_cfg } = &callback.body else { panic!("a callback of blocks") };
        assert_eq!(sub_cfg.lane_branches.len(), lanes);
        let compiled = translate_gfx10_to_spirv(&code, &structures_compute_options()).expect("translate");
        spirv_val(&compiled.words).expect("spirv-val");
    }
}

/// Each way out of such a branch leaves EXEC with its own lanes, and a lane mask is read as one value for all lanes: it
/// has to be made anew from every lane on each way and where the ways meet, or the code after it runs for one way only.
#[test]
fn lanes_that_part_in_a_callback_share_one_exec_where_they_meet() {
    let mut a = walk_inputs(&[32]);
    walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64: false, body: callback_branches_on_the_instance });
    a.global_store(0x1C, 1, 24, 0, 32);
    a.global_store(0x1C, 1, 32, 0, 36);
    a.sopp(0x01, 0);
    let compiled = translate_gfx10_to_spirv(&a.bytes(), &structures_compute_options()).expect("translate");
    spirv_val(&compiled.words).expect("spirv-val");

    // A block that makes EXEC anew takes a ballot before it reads any mask.
    let ops: Vec<_> = spirv_ops(&compiled.words).collect();
    let mut remade = HashSet::new();
    let mut fresh = None;
    for (op, args) in &ops {
        match *op {
            OP_LABEL => fresh = Some(args[0]),
            OP_GROUP_NON_UNIFORM_BALLOT => remade.extend(fresh.take()),
            OP_GROUP_NON_UNIFORM_INVERSE_BALLOT => fresh = None,
            _ => {}
        }
    }
    let split = ops.windows(2).any(|w| {
        w[0].0 == OP_SELECTION_MERGE
            && w[1].0 == OP_BRANCH_CONDITIONAL
            && remade.contains(&w[0].1[0])
            && w[1].1[1..3].iter().all(|way| remade.contains(way))
    });
    assert!(split, "a branch whose ways and meeting point each make EXEC anew");
}

/// The console's first hit is as a rule its nearest, a host's any: only a program that does not read how far the hit is
/// may leave the choice to the host.
#[test]
fn a_first_hit_whose_distance_is_read_is_the_nearest() {
    for (stored, first_hit) in [(23, false), (24, true)] {
        let mut a = walk_inputs(&[32]);
        walk(&mut a, 2, 6, [24, 25], Accept::FirstHit { body: commit_above_0_3 });
        a.global_store(0x1C, 1, stored, 0, 32);
        a.sopp(0x01, 0);
        let code = a.bytes();
        let cfg = Cfg::build(&code, false, 0).expect("cfg");
        let plan = analyze(&cfg, false);
        assert_ne!(plan.query_list[0].const_ray_flags & ray_flag::ACCEPT_FIRST_HIT_AND_END_SEARCH, 0);

        let compiled = translate_gfx10_to_spirv(&code, &structures_compute_options()).expect("translate");
        spirv_val(&compiled.words).expect("spirv-val");
        let flags = spirv_ops(&compiled.words)
            .find(|(op, _)| *op == OP_RAY_QUERY_INITIALIZE_KHR)
            .map(|(_, args)| args[2])
            .expect("a query");
        let value = spirv_ops(&compiled.words)
            .find(|(op, args)| *op == OP_CONSTANT && args[1] == flags)
            .map(|(_, args)| args[2])
            .expect("constant ray flags");
        assert_eq!(value & ray_flag::ACCEPT_FIRST_HIT_AND_END_SEARCH != 0, first_hit, "v{stored} read");
    }
}

/// A slot holds its T# in the card's layout. The load of one in a callback has to be known as such like any other, or
/// the sample moves the mip bits of words that already are the card's: a texture whose last level is odd then starts
/// past its end and reads as nothing, and the leaves that ask it for their alpha cast no shadow.
#[test]
fn a_texture_loaded_for_a_callback_keeps_the_cards_words_on_gfx12() {
    fn load(a: &mut Gfx10Asm) {
        a.push(0xF40C_0404); // s_load_dwordx8 s[16:23], s[8:9], 0
        a.push(0xFA00_0000);
    }
    fn sample(a: &mut Gfx10Asm) {
        a.push(0xF090_0808); // image_sample_l v61, v[57:59], s[16:23], s[0:3] dmask:0x8 dim:2D
        a.push(0x0004_3D39);
        a.vop3_lit(0x006, 24, 0, vreg(61), 0xFF, 0, 0.125f32.to_bits()); // v_cmp_ge_f32 s24
        commit_where(a, 24);
    }
    fn load_and_sample(a: &mut Gfx10Asm) {
        load(a);
        sample(a);
    }
    let gfx12 = {
        let mut options = structures_compute_options();
        options.target.gfx = HostGfx::Gfx12;
        ShaderOptions { strip_custom_ext_for_validation: true, ..options }
    };
    for (name, before, body) in [
        ("loaded in the callback", None, load_and_sample as fn(&mut Gfx10Asm)),
        ("loaded before the walk", Some(load as fn(&mut Gfx10Asm)), sample),
    ] {
        let mut a = walk_inputs(&[32]);
        if let Some(before) = before {
            before(&mut a);
        }
        walk(&mut a, 2, 6, [24, 25], Accept::Callback { wave64: false, body });
        a.global_store(0x1C, 1, 24, 0, 32);
        a.sopp(0x01, 0);
        let code = a.bytes();
        let (_, plan) = crate::spirv::lifted(&code, &gfx12).expect("lift");
        assert!(plan.query_list[0].callback.is_some(), "{name}: a callback");
        let found = plan.tsharps.as_ref().expect("the descriptors are followed");
        assert_eq!((found.loads.len(), found.direct.len()), (1, 1), "{name}");
        let compiled = translate_gfx10_to_spirv(&code, &gfx12).expect("translate");
        spirv_val(&compiled.words).expect("spirv-val");
        // The console's words are made for the registers (last level's top bit), and none of the sample's are made
        // back from them (base level's low bits).
        let constant = |value: u32| spirv_ops(&compiled.words).any(|(op, args)| op == OP_CONSTANT && args.get(2) == Some(&value));
        assert!(constant(1 << 19), "{name}: the load makes the console's words");
        assert!(!constant(0xF000), "{name}: the sample makes the card's words again");
    }
}
