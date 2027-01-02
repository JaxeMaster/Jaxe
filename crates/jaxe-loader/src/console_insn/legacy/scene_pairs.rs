//! A five-byte call cannot replace a four-byte operation on its own.
//! The parent has verified the first instruction and original function.
//! Consume one more instruction only for checked straight-line sequences.
use super::*;
use std::ops::Range;

fn adjacent(a: &Ins, b: &Ins) -> bool {
    // All instances of this register pair in the approved image were
    // checked for direct entries to the pack. Both must be candidates.
    a.code() == VEX_Vpcmpgtq_ymm_ymm_ymmm256
        && b.code() == VEX_Vpackssdw_ymm_ymm_ymmm256
        && b.len() == 4
        && a.op2_kind() == OpKind::Register
        && b.op2_kind() == OpKind::Register
}

// In the approved image, repeated 4-byte packs feed either a second
// signed pack or a register extract of the upper half. Keep both inputs
// live. Two ambiguous destinations stay on the original path.
fn pack_chain(ip: u32, a: &Ins, b: &Ins) -> bool {
    a.len() == 4
        && !matches!(ip, 0xb53888 | 0x1333121)
        && matches!(
            a.code(),
            VEX_Vpackssdw_ymm_ymm_ymmm256 | VEX_Vpacksswb_ymm_ymm_ymmm256
        )
        && a.op2_kind() == OpKind::Register
        && match b.code() {
            VEX_Vextracti128_xmmm128_ymm_imm8 => {
                b.op0_kind() == OpKind::Register
                    && b.immediate8() == 1
                    && b.op1_register() == a.op0_register()
            }
            VEX_Vpacksswb_ymm_ymm_ymmm256 => {
                a.mnemonic() == Mnemonic::Vpackssdw
                    && b.len() == 4
                    && b.op2_kind() == OpKind::Register
                    && (b.op1_register() == a.op0_register()
                        || b.op2_register() == a.op0_register())
            }
            _ => false,
        }
}

fn plain_tail(a: &Ins, b: &Ins, playing: bool, streaming: bool) -> bool {
    use Mnemonic::*;
    if a.mnemonic() == Vpcmpeqd && b.mnemonic() == Nop {
        return true;
    }
    let address = b.mnemonic() == Lea
        && b.memory_base() != Register::RSP
        && !b.is_ip_rel_memory_operand()
        && !b.has_segment_prefix();
    let more = playing
        && matches!(
            (a.mnemonic(), b.mnemonic()),
            (Tzcnt, Imul | Cmovb | Test)
                | (Vpcmpeqd, Vtestps | Vblendvps | Dec | Mov)
                | (Vpaddd, Vmovd | Vpshufd)
        );
    (more
        || (streaming
            && matches!(
                (a.mnemonic(), b.mnemonic()),
                (Vpcmpeqd, Add) | (Vpaddq | Vpaddd, Cmp)
            ))
        || matches!(
            (a.mnemonic(), b.mnemonic()),
            (
                Lzcnt | Tzcnt,
                Mov | Sub | Shl | Vpshufd | Add | Cmp | And | Lea
            ) | (
                Vpcmpeqd,
                Imul | Lea | Vandps | Vpcmpeqd | Vpxor | Xor | Vmovq
            ) | (Vpcmpgtd, Vtestps)
                | (Vpaddd, Vcvtdq2ps | Add)
                | (Vpaddq, Add | Vpshufd)
        ))
        && (0..b.op_count()).all(|n| match b.op_kind(n) {
            OpKind::Register => b.op_register(n).full_register() != Register::RSP,
            OpKind::Immediate8
            | OpKind::Immediate32
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64 => true,
            OpKind::Immediate32to64 => playing,
            OpKind::Memory => address,
            _ => false,
        })
        && !b.cpuid_features().contains(&CpuidFeature::AVX2)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower(
    address: usize,
    rva: u32,
    ops: &[Ins],
    idx: usize,
    code: &[u8],
    expected: &[u8],
    floor: usize,
    allowed: &[u32],
    m: Missing,
) -> Option<(Range<usize>, Vec<u8>)> {
    let a = &ops[idx];
    let next = ops.get(idx + 1);
    let start = a.ip() as usize;
    let mid = a.next_ip() as usize;
    let pack = next.is_some_and(|b| adjacent(a, b));
    let ip = rva + start as u32;
    let streaming =
        stream() && (crate::hooks::stream_pair(ip) || next.is_some_and(|b| pack_chain(ip, a, b)));
    let playing = streaming || (play() && crate::hooks::play_pair(ip));
    if !pack && !playing && !crate::hooks::scene_pair(ip) {
        return None;
    }
    // Prefer a register-only predecessor where moving the following
    // store, indexed load or branch would be unsafe. No prologue bytes.
    let prev = idx.checked_sub(1).map(|k| &ops[k]);
    let leading = prev.filter(|p| match (p.mnemonic(), a.mnemonic()) {
        // A 13-byte alignment NOP follows this compare. The preceding
        // blend is register-only and shares no interior branch target.
        (Mnemonic::Vblendvps, Mnemonic::Vpcmpeqd) if streaming && ip == 0x5250b2f => {
            p.code() == VEX_Vblendvps_xmm_xmm_xmmm128_xmm && p.op2_kind() == OpKind::Register
        }
        (Mnemonic::Lea, Mnemonic::Lzcnt) if streaming && ip == 0x1bf488f => {
            p.code() == Lea_r32_m
                && p.op0_register() == Register::R8D
                && p.memory_base() == Register::RDX
                && p.memory_index() == Register::R8
        }
        (Mnemonic::Mov, Mnemonic::Vpcmpeqd) if streaming && ip == 0x547bfc0 => {
            p.code() == Mov_r32_imm32 && p.op0_register() == Register::R9D
        }
        (Mnemonic::And, Mnemonic::Tzcnt) => {
            p.code() == And_rm32_imm8
                && p.op0_kind() == OpKind::Register
                && (p.op0_register() == a.op0_register()
                    || (playing && p.op0_register() == a.op1_register()))
                && p.immediate8to32() == 31
        }
        (Mnemonic::Sete, Mnemonic::Tzcnt) => {
            p.op0_register() == Register::BPL || (playing && p.op0_register() == Register::BL)
        }
        (Mnemonic::Vpxor, Mnemonic::Vpsubq) if playing => {
            p.code() == VEX_Vpxor_ymm_ymm_ymmm256 && p.op2_kind() == OpKind::Register
        }
        (Mnemonic::Vxorps, Mnemonic::Vpcmpeqd) => {
            p.code() == VEX_Vxorps_xmm_xmm_xmmm128 && p.op2_kind() == OpKind::Register
        }
        _ => false,
    });
    let (from, split, to) = if let Some(prev) = leading {
        let off = prev.ip() as usize;
        if off < floor {
            return None;
        }
        if prev.mnemonic() == Mnemonic::Vpxor {
            // This prefix has already been translated to register VXORPD.
            if !super::super::native::replacement(prev, &code[off..start])
                .is_some_and(|new| new[..prev.len()] == expected[off..start])
            {
                return None;
            }
        } else if code[off..start] != expected[off..start] {
            return None;
        }
        (off, start, mid)
    } else {
        let end = next?.next_ip() as usize;
        if code[mid..end] != expected[mid..end] {
            // Certain integer extracts and XORs have already become
            // equal-length AVX1 operations at this exact instruction.
            let b = next?;
            if !playing
                || b.op0_kind() != OpKind::Register
                || (!streaming && b.mnemonic() == Mnemonic::Vinserti128)
                || !matches!(
                    b.mnemonic(),
                    Mnemonic::Vextracti128
                        | Mnemonic::Vpxor
                        | Mnemonic::Vpand
                        | Mnemonic::Vinserti128
                )
                || (0..b.op_count()).any(|n| b.op_kind(n) == OpKind::Memory)
                || !super::super::native::replacement(b, &code[mid..end])
                    .is_some_and(|new| new[..b.len()] == expected[mid..end])
            {
                return None;
            }
        }
        (start, mid, end)
    };
    if !(5..=15).contains(&(to - from))
        || ops
            .iter()
            .any(|i| i.op0_kind() == OpKind::NearBranch64 && i.near_branch_target() == split as u64)
    {
        return None;
    }
    let mut stub = expected[from..start].to_vec();
    // The branch in this loop enters the instruction after the compare.
    // Pair it with its RIP-relative input instead. Keep the 4-byte read.
    if playing && a.code() == VEX_Vpbroadcastd_xmm_xmmm32 && a.memory_base() == Register::RIP {
        let b = next?;
        if b.code() != VEX_Vpcmpeqd_ymm_ymm_ymmm256
            || b.op2_kind() != OpKind::Register
            || allowed.binary_search(&(rva + mid as u32)).is_err()
        {
            return None;
        }
        stub.extend(super::super::memory::load(
            a,
            address + start,
            VEX_Vmovss_xmm_m32,
            a.op0_register(),
            8,
        )?);
        let mut op = *a;
        op.set_op1_kind(OpKind::Register);
        op.set_op1_register(a.op0_register());
        stub.extend(vector_native::register_op(&op)?);
        stub.extend(vector_native::register_op(b)?);
        stub.push(0xc3);
        return Some((from..to, stub));
    }
    if matches!(a.mnemonic(), Mnemonic::Tzcnt | Mnemonic::Lzcnt) {
        stub.extend(integer::lower(a, m)?);
    } else {
        stub.extend(vector_native::register_op(a)?);
    }
    if leading.is_some() {
        stub.push(0xc3);
        return Some((from..to, stub));
    }
    let b = next?;
    let end = to;
    if playing && code[mid..end] != expected[mid..end] {
        // Checked by native::replacement above. No branch or PC-relative
        // access is relocated by copying the prepared register instruction.
        stub.extend_from_slice(&expected[mid..end]);
    } else if streaming
        && ip == 0x25f67ff
        && b.code() == Lea_r64_m
        && b.op0_register() == Register::RSI
        && b.memory_base() == Register::RIP
    {
        // LEA takes the original PC, not the stub's. MOV does not alter flags.
        let absolute = (address as u64).wrapping_add(b.ip_rel_memory_address());
        let mut enc = Encoder::new(64);
        enc.encode(&Ins::with2(Mov_r64_imm64, Register::RSI, absolute).ok()?, 0)
            .ok()?;
        stub.extend(enc.take_buffer());
    } else if streaming
        && !b.has_segment_prefix()
        && matches!(
            (
                ip,
                b.code(),
                b.memory_base(),
                b.memory_index(),
                b.memory_index_scale(),
                b.memory_displacement64()
            ),
            (
                0x78ccd0,
                Mov_rm64_imm32,
                Register::RCX,
                Register::None,
                1,
                0
            ) | (0x5464bff, Cmp_rm32_r32, Register::R11, Register::RSI, 8, 16)
        )
    {
        stub.extend_from_slice(&code[mid..end]);
    } else if pack
        || (streaming
            && b.op2_kind() == OpKind::Register
            && matches!(
                (a.mnemonic(), b.mnemonic()),
                (Mnemonic::Vpackssdw, Mnemonic::Vpacksswb)
                    | (Mnemonic::Vpcmpeqd, Mnemonic::Vpsllvq)
                    | (Mnemonic::Vpsubq, Mnemonic::Vpaddq)
                    | (Mnemonic::Vpaddb, Mnemonic::Vpaddb)
            ))
        || (playing
            && matches!(
                (a.mnemonic(), b.mnemonic()),
                (
                    Mnemonic::Vpaddd,
                    Mnemonic::Vpaddd | Mnemonic::Vpermq | Mnemonic::Vpshufd
                ) | (Mnemonic::Vpaddq, Mnemonic::Vpsrlvq)
                    | (Mnemonic::Vpcmpeqd, Mnemonic::Vpcmpeqd | Mnemonic::Vpsubd)
                    | (Mnemonic::Vpsadbw, Mnemonic::Vpackusdw)
            )
            && b.cpuid_features() == [CpuidFeature::AVX2])
        || matches!(
            (a.mnemonic(), b.mnemonic()),
            (Mnemonic::Vpslld, Mnemonic::Vpaddd)
                | (Mnemonic::Vpaddq, Mnemonic::Vpaddq | Mnemonic::Vpcmpgtq)
                | (Mnemonic::Vpcmpeqq, Mnemonic::Vpackssdw)
                | (Mnemonic::Vpcmpeqd, Mnemonic::Vpcmpeqw)
        )
    {
        if allowed.binary_search(&(rva + mid as u32)).is_err() {
            return None;
        }
        if b.op2_kind() == OpKind::Memory {
            if b.code() != VEX_Vpcmpeqw_ymm_ymm_ymmm256 {
                return None;
            }
            // The memory stub restores all its scratch state and returns.
            stub.extend(super::super::memory::lower(b, address + mid, m)?);
            return Some((from..to, stub));
        }
        stub.extend(vector_native::register_op(b)?);
    } else if matches!(
        (a.mnemonic(), b.code()),
        (Mnemonic::Vpcmpeqd, VEX_Vmovsd_xmm_m64) | (Mnemonic::Vpaddd, VEX_Vbroadcastss_ymm_m32)
    ) && b.memory_base() == Register::RIP
    {
        stub.extend(super::super::memory::load(
            b,
            address + mid,
            b.code(),
            b.op0_register(),
            8,
        )?);
    } else if playing
        && a.mnemonic() == Mnemonic::Vpcmpeqd
        && b.code() == VEX_Vmovdqu_ymmm256_ymm
        && !b.has_segment_prefix()
        && matches!(b.memory_base(), Register::RSI | Register::RBP)
        && b.memory_index() == Register::None
    {
        stub.extend_from_slice(&code[mid..end]);
    } else if plain_tail(a, b, playing, streaming) {
        stub.extend_from_slice(&code[mid..end]);
    } else {
        return None;
    }
    stub.push(0xc3);
    Some((from..to, stub))
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::ALL;
    use super::*;

    fn emitted(
        bytes: &[u8],
        expected: &[u8],
        rva: u32,
        idx: usize,
        floor: usize,
        sites: &[u32],
    ) -> bool {
        let ops: Vec<_> = Decoder::new(64, bytes, DecoderOptions::NONE)
            .into_iter()
            .collect();
        lower(0, rva, &ops, idx, bytes, expected, floor, sites, ALL).is_some()
    }

    #[test]
    fn compare_pack_requires_two_verified_register_ops_with_no_interior_entry() {
        let pair = [0xc4, 0xe2, 0x7d, 0x37, 0xc1, 0xc5, 0xfd, 0x6b, 0xc1];
        assert!(emitted(&pair, &pair, 0, 0, 0, &[0, 5]));
        assert!(!emitted(&pair, &pair, 0, 0, 0, &[0]));
        let mut changed = pair;
        changed[8] ^= 1;
        assert!(!emitted(&pair, &changed, 0, 0, 0, &[0, 5]));
        changed[8] = 0x01;
        assert!(!emitted(&changed, &changed, 0, 0, 0, &[0, 5]));
        let mut jump = vec![0xeb, 5];
        jump.extend(pair);
        assert!(!emitted(&jump, &jump, 0, 1, 0, &[2, 7]));
    }

    #[test]
    fn pack_chains_require_both_sites_and_no_branch_into_the_second_pack() {
        let bytes = [0xc5, 0xfd, 0x6b, 0xc9, 0xc5, 0xfd, 0x63, 0xc9];
        assert_eq!(emitted(&bytes, &bytes, 0, 0, 0, &[0, 4]), stream());
        assert!(!emitted(&bytes, &bytes, 0, 0, 0, &[0]));
        for ip in [0xb53888, 0x1333121] {
            assert!(!emitted(&bytes, &bytes, ip, 0, 0, &[ip, ip + 4]));
        }
        let mut unrelated = bytes;
        unrelated[7] = 0xc2;
        assert!(!emitted(&unrelated, &unrelated, 0, 0, 0, &[0, 4]));
        let mut jump = vec![0xeb, 4];
        jump.extend(bytes);
        assert!(!emitted(&jump, &jump, 0, 1, 0, &[2, 6]));
        let mut bad = bytes;
        bad[7] ^= 1;
        assert!(!emitted(&bytes, &bad, 0, 0, 0, &[0, 4]));
    }

    #[test]
    fn indexed_stack_reads_require_the_verified_producer_or_back_edge() {
        let decode = |s: &[u8]| {
            Decoder::new(64, s, DecoderOptions::NONE)
                .into_iter()
                .collect::<Vec<_>>()
        };
        let mut shift = decode(&[
            0x89, 0xc7, 0xc1, 0xe0, 5, 0xd1, 0xff, 0xc4, 0xe2, 0xfb, 0xf7, 0x4c, 0xfc, 0x30,
        ]);
        assert_eq!(play_index(&shift, 3, 0x52d0998), stream());
        shift[2].set_op0_register(Register::EAX);
        assert!(!play_index(&shift, 3, 0x52d0998));
        let mixer = [
            0x31, 0xd2, 0xc5, 0xf8, 0x28, 0x84, 0x14, 0xf0, 0x3e, 0, 0, 0xc4, 0xe2, 0x79, 0xac,
            0x44, 0x14, 0x70, 0xc5, 0xf8, 0x29, 0x44, 0x14, 0x70, 0x48, 0x83, 0xc2, 0x10, 0x48,
            0x39, 0xd0, 0x75, 0xe1,
        ];
        let mut ops = decode(&mixer);
        assert_eq!(stream_mix(&ops, 2, 0x4ed4320), stream());
        ops[4].set_immediate8(0xf0);
        assert!(!stream_mix(&ops, 2, 0x4ed4320));
        let mut entry = vec![0xeb, 2];
        entry.extend(mixer);
        assert!(!stream_mix(&decode(&entry), 3, 0x4ed4320));
    }

    #[test]
    fn relocated_lea_uses_the_original_instruction_end_and_signed_displacement() {
        if !stream() {
            return;
        }
        let bytes = [
            0xc5, 0xfd, 0x76, 0xc0, 0x48, 0x8d, 0x35, 0x80, 0xff, 0xff, 0xff,
        ];
        let ops = Decoder::new(64, &bytes, DecoderOptions::NONE)
            .into_iter()
            .collect::<Vec<_>>();
        let ip = 0x25f67ff;
        let (_, stub) = lower(0x1_0000_0000, ip, &ops, 0, &bytes, &bytes, 0, &[ip], ALL).unwrap();
        let mov = Decoder::new(64, &stub, DecoderOptions::NONE)
            .into_iter()
            .find(|i| i.code() == Mov_r64_imm64 && i.op0_register() == Register::RSI)
            .unwrap();
        assert_eq!(mov.immediate64(), 0x1_0000_0000 + 11 - 128);
    }

    #[test]
    fn count_prefix_must_be_unmodified_and_outside_the_prologue() {
        let pair = [0x83, 0xe0, 31, 0xf3, 0x0f, 0xbc, 0xc0];
        let rva = 0x139dc6 - 3;
        let mut live = pair;
        live[3..5].copy_from_slice(&[0x0f, 0x0b]);
        assert!(emitted(&pair, &live, rva, 1, 0, &[rva + 3]));
        assert!(!emitted(&pair, &live, rva, 1, 1, &[rva + 3]));
        live[2] = 30;
        assert!(!emitted(&pair, &live, rva, 1, 0, &[rva + 3]));
        let mut branch = vec![0xeb, 3];
        branch.extend(pair);
        assert!(!emitted(&branch, &branch, rva - 2, 2, 0, &[rva + 3]));
    }

    #[test]
    fn short_compare_keeps_branch_target_after_pair_and_requires_intact_input() {
        let rva = 0x5250d50;
        // A back edge enters the conversion following the compare.
        let mut bytes = [
            0xc4, 0xe2, 0x79, 0x58, 0x0d, 0, 0, 0, 0, 0xc5, 0xc5, 0x76, 0xff, 0xc5, 0x7a, 0x5b,
            0xc4, 0x75, 0xfa,
        ];
        let sites = [rva, rva + 9];
        assert_eq!(emitted(&bytes, &bytes, rva, 0, 0, &sites), play());
        assert!(!emitted(&bytes, &bytes, rva, 0, 0, &[rva]));
        assert!(!emitted(&bytes, &bytes, rva, 1, 0, &sites));
        let mut changed = bytes;
        changed[12] ^= 1;
        assert!(!emitted(&bytes, &changed, rva, 0, 0, &sites));
        bytes[18] = 0xf6; // now the edge enters the comparison itself
        assert!(!emitted(&bytes, &bytes, rva, 0, 0, &sites));
    }

    #[test]
    fn indexed_read_needs_zero_extended_index_without_a_bypassing_branch() {
        for (ip, seq) in [
            (
                0x52d09db,
                &[
                    0xd1, 0xf8, 0x80, 0xe1, 0x20, 0x8d, 0x50, 1, 0xc4, 0xe2, 0x70, 0xf5, 0x4c,
                    0xc4, 0x30,
                ][..],
            ),
            (
                0x2e6b8e8,
                &[
                    0xc1, 0xe1, 2, 0xc4, 0x42, 0x79, 0xb9, 0xcc, 0xc4, 0xe2, 0x79, 0xb9, 0xd9,
                    0xc4, 0xe2, 0x69, 0xa9, 0x44, 0x0c, 0x60,
                ],
            ),
        ] {
            let decode = |s: &[u8]| {
                Decoder::new(64, s, DecoderOptions::NONE)
                    .into_iter()
                    .collect::<Vec<_>>()
            };
            let mut ops = decode(seq);
            assert_eq!(play_index(&ops, 3, ip), play());
            assert!(!play_index(&ops, 3, ip + 1));
            ops[0].set_op0_register(Register::EDX);
            assert!(!play_index(&ops, 3, ip));
            let mut branch = vec![0xeb, ops[0].len() as u8];
            branch.extend(seq);
            assert!(!play_index(&decode(&branch), 4, ip));
        }
    }
}
