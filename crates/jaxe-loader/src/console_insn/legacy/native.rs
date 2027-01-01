//! Same-length AVX equivalents for bit operations, moves and shuffles.
//! Nothing here emits branches, touches scratch registers or changes flags.
use super::*;
use iced_x86::Code::*;

/// Return a replacement only after decoding the full candidate at the
/// original IP. Verify the operand identities, addressing and immediate.
pub(super) fn replacement(ins: &Instruction, src: &[u8]) -> Option<[u8; 15]> {
    if !matches!(src.first(), Some(0xc4 | 0xc5)) {
        return None;
    }
    let mut expected = *ins;
    let mut out = [0u8; 15];
    let len = src.len();
    let (to, opcode) = match ins.code() {
        VEX_Vpand_ymm_ymm_ymmm256 => (VEX_Vandpd_ymm_ymm_ymmm256, 0x54),
        VEX_Vpandn_ymm_ymm_ymmm256 => (VEX_Vandnpd_ymm_ymm_ymmm256, 0x55),
        VEX_Vpor_ymm_ymm_ymmm256 => (VEX_Vorpd_ymm_ymm_ymmm256, 0x56),
        VEX_Vpxor_ymm_ymm_ymmm256 => (VEX_Vxorpd_ymm_ymm_ymmm256, 0x57),
        VEX_Vpblendd_xmm_xmm_xmmm128_imm8 => (VEX_Vblendps_xmm_xmm_xmmm128_imm8, 0x0c),
        VEX_Vpblendd_ymm_ymm_ymmm256_imm8 => (VEX_Vblendps_ymm_ymm_ymmm256_imm8, 0x0c),
        VEX_Vperm2i128_ymm_ymm_ymmm256_imm8 => (VEX_Vperm2f128_ymm_ymm_ymmm256_imm8, 0x06),
        VEX_Vinserti128_ymm_ymm_xmmm128_imm8 => (VEX_Vinsertf128_ymm_ymm_xmmm128_imm8, 0x18),
        VEX_Vextracti128_xmmm128_ymm_imm8 => (VEX_Vextractf128_xmmm128_ymm_imm8, 0x19),
        VEX_Vbroadcasti128_ymm_m128 => (VEX_Vbroadcastf128_ymm_m128, 0x1a),
        VEX_Vpbroadcastd_ymm_xmmm32 if ins.op1_kind() == OpKind::Memory => {
            (VEX_Vbroadcastss_ymm_m32, 0x18)
        }
        VEX_Vpbroadcastq_ymm_xmmm64 if ins.op1_kind() == OpKind::Memory => {
            (VEX_Vbroadcastsd_ymm_m64, 0x19)
        }
        VEX_Vbroadcastss_xmm_xmm | VEX_Vpbroadcastd_xmm_xmmm32
            if len == 5 && ins.op1_kind() == OpKind::Register =>
        {
            // A two-byte VEX prefix makes room for the zero shuffle mask.
            // High second sources need a three-byte VEX, so leave those alone.
            let r = ins.op1_register().number();
            if r >= 8 {
                return None;
            }
            expected.set_code(VEX_Vshufps_xmm_xmm_xmmm128_imm8);
            expected.set_op2_register(ins.op1_register());
            expected.set_op3_kind(OpKind::Immediate8);
            expected.set_immediate8(0);
            out[..5].copy_from_slice(&[
                0xc5,
                (src[1] & 128) | ((!r as u8 & 15) << 3),
                0xc6,
                src[4],
                0,
            ]);
            return verified(out, len, expected);
        }
        _ => return None,
    };
    expected.set_code(to);
    out[..len].copy_from_slice(src);
    out[if src[0] == 0xc4 { 3 } else { 2 }] = opcode;
    verified(out, len, expected)
}
fn verified(bytes: [u8; 15], len: usize, expected: Instruction) -> Option<[u8; 15]> {
    let decoded = Decoder::with_ip(64, &bytes[..len], expected.ip(), DecoderOptions::NONE).decode();
    (decoded == expected && decoded.len() == len && decoded.cpuid_features() == [CpuidFeature::AVX])
        .then_some(bytes)
}
