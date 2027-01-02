//! Pair short register operations only with a complete, verified successor.
//! The caller checked the first operation, section, prologue and mapping.
use super::*;

// In the first loop RCX runs from 0x26c through 0x43c in steps of
// sixteen, giving aligned offsets 0x90..=0x260 in a 0x2a8-byte frame.
// The second loop counts R10 down from 3 and exits before reading at 1.
// In the last function both FMA candidates precede the stack array
// initialization. Neither loop can return to them. All three indexed
// instructions stay in place in the hash-identified functions.
pub(super) fn bounded_stack(rva: u32, i: &Ins) -> bool {
    matches!(
        (
            rva,
            i.ip(),
            i.code(),
            i.memory_index(),
            i.memory_index_scale(),
            i.memory_displacement64() as i64
        ),
        (
            0x355b170,
            0x106,
            VEX_Vmovaps_xmmm128_xmm,
            Register::RCX,
            1,
            -0x1dc
        ) | (0x2b97520, 0xff, VEX_Vmovss_xmm_m32, Register::R10, 4, -4)
            | (0x54b82c0, 0xe0, VEX_Vmovss_xmm_m32, Register::RCX, 4, -4)
    )
}

// Some successors are independent branch destinations. Use only these
// audited predecessors instead, retaining the original PC for broadcasts.
#[allow(clippy::too_many_arguments)]
pub(super) fn leading(
    address: usize,
    rva: u32,
    ops: &[Ins],
    idx: usize,
    code: &[u8],
    expected: &[u8],
    floor: usize,
    m: Missing,
) -> Option<(usize, Vec<u8>)> {
    let a = &ops[idx];
    let prev = ops.get(idx.checked_sub(1)?)?;
    let ip = rva + a.ip() as u32;
    let playback_pair = playback()
        && matches!(
            (ip, prev.mnemonic(), a.mnemonic()),
            (0x147e9f2, Mnemonic::Xor, Mnemonic::Tzcnt)
                | (
                    0x6658a
                        | 0x667b7
                        | 0x35a6d27
                        | 0x7f0ae8
                        | 0x7f0c04
                        | 0x329b220
                        | 0x35b479b
                        | 0x4eacd0a
                        | 0x5099da1,
                    Mnemonic::And,
                    Mnemonic::Tzcnt
                )
                | (
                    0x5018026
                        | 0x5018037
                        | 0x5018706
                        | 0x5018717
                        | 0x5018ec6
                        | 0x5018ed7
                        | 0x5019596
                        | 0x50195a7,
                    Mnemonic::Vpandn,
                    Mnemonic::Vpsllq
                )
                | (0x7f0b56, Mnemonic::Movzx, Mnemonic::Tzcnt)
                | (0x50c0334, Mnemonic::Sete, Mnemonic::Tzcnt)
                | (0xa7511d, Mnemonic::Shr, Mnemonic::Lzcnt)
                | (0x55095dd, Mnemonic::Xor, Mnemonic::Vpcmpeqd)
                | (0x55d4aee, Mnemonic::Vblendvps, Mnemonic::Vpcmpeqd)
                | (0x5017fdc, Mnemonic::Mov, Mnemonic::Vpcmpeqd)
                | (0x51e562d | 0x51e5703, Mnemonic::Vmovdqa, Mnemonic::Vpaddd)
        )
        && registers(prev);
    if !playback_pair
        && !matches!(
            ip,
            0x6c46d8
                | 0x102fb4a
                | 0x12a117d
                | 0x1580721
                | 0x1d24229
                | 0x1fbee0e
                | 0x2285d1a
                | 0x25f8dc8
                | 0x4e72492
                | 0x504cc91
                | 0x5111b8f
                | 0x552824e
        )
    {
        return None;
    }
    let from = prev.ip() as usize;
    let mid = a.ip() as usize;
    if from < floor
        || prev.len() > 11
        || !registers(a)
        || ops.iter().any(|i| {
            i.op0_kind() == OpKind::NearBranch64
                && (prev.ip() + 1..a.next_ip()).contains(&i.near_branch_target())
        })
    {
        return None;
    }
    let old = &code[from..mid];
    let new = &expected[from..mid];
    let mut stub = if old != new {
        let prepared_shift = playback_pair
            && a.code() == VEX_Vpsllq_ymm_ymm_xmmm128
            && prev.code() == VEX_Vpandn_ymm_ymm_ymmm256;
        if !(prepared_shift || (ip == 0x504cc91 && prev.mnemonic() == Mnemonic::Vpxor))
            || !registers(prev)
            || !super::super::native::replacement(prev, old).is_some_and(|s| &s[..old.len()] == new)
        {
            return None;
        }
        new.to_vec()
    } else if ip == 0x552824e
        && prev.code() == VEX_Vbroadcastss_ymm_m32
        && prev.memory_base() == Register::RIP
    {
        super::super::memory::load(prev, address + from, prev.code(), prev.op0_register(), 8)?
    } else if prev.mnemonic() == Mnemonic::Vpandn {
        // Never replay an unconverted 256-bit integer instruction on AVX1.
        return None;
    } else if playback_pair || plain(prev) {
        old.to_vec()
    } else {
        return None;
    };
    stub.extend(match a.mnemonic() {
        Mnemonic::Tzcnt => integer::lower(a, m)?,
        Mnemonic::Lzcnt if playback_pair => integer::lower(a, m)?,
        Mnemonic::Vpaddd | Mnemonic::Vpsllq if playback_pair => vector_native::register_op(a)?,
        Mnemonic::Vpcmpeqd => vector_native::register_op(a)?,
        _ => return None,
    });
    stub.push(0xc3);
    Some((from, stub))
}

fn registers(i: &Ins) -> bool {
    !i.has_segment_prefix()
        && (0..i.op_count()).all(|n| match i.op_kind(n) {
            OpKind::Register => i.op_register(n).full_register() != Register::RSP,
            OpKind::Immediate8
            | OpKind::Immediate32
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate32to64 => true,
            _ => false,
        })
}

fn plain(i: &Ins) -> bool {
    use Mnemonic::*;
    if i.mnemonic() == Lea {
        return !i.has_segment_prefix()
            && !i.is_ip_rel_memory_operand()
            && i.memory_base() != Register::RSP
            && i.op0_register().full_register() != Register::RSP;
    }
    registers(i)
        && matches!(
            i.mnemonic(),
            Mov | Test
                | Add
                | Sub
                | Cmp
                | Imul
                | Xor
                | And
                | Shl
                | Cmovb
                | Cmova
                | Vmovq
                | Vmovd
                | Vxorps
                | Vpxor
                | Vpcmpeqd
                | Vtestps
                | Vblendvps
        )
        && !i.cpuid_features().contains(&CpuidFeature::AVX2)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower(
    address: usize,
    rva: u32,
    ops: &[Ins],
    idx: usize,
    code: &[u8],
    expected: &[u8],
    allowed: &[u32],
    m: Missing,
) -> Option<(usize, Vec<u8>)> {
    use Mnemonic::*;
    let a = &ops[idx];
    let b = ops.get(idx + 1)?;
    let mid = a.next_ip() as usize;
    let end = b.next_ip() as usize;
    let ip = rva + a.ip() as u32;
    // Cross-function references and ambiguous data / branch targets
    // identified by the whole-image audit. Local checks alone miss them.
    if matches!(
        ip,
        0x478c80c
            | 0x4854d1e
            | 0xb53870
            | 0xb53888
            | 0x1333121
            | 0x43b1a33
            | 0x3c3cc49
            | 0xb3220e
            | 0x9d811
            | 0x3d6829
            | 0x1dd40f4
    ) || a.len() != 4
        || !registers(a)
        || b.len() > 11
        || !(matches!(
            a.mnemonic(),
            Tzcnt
                | Lzcnt
                | Vpcmpeqd
                | Vpcmpgtd
                | Vpaddq
                | Vpaddd
                | Vpaddb
                | Vpsubq
                | Vpackssdw
                | Vpacksswb
                | Vpsadbw
                | Vpmovmskb
        ) || (playback() && matches!(ip, 0x55d4a03 | 0x7d167f) && a.mnemonic() == Vpsubd)
            || (playback()
                && matches!(ip, 0x5018015 | 0x50186f5 | 0x5018eb5 | 0x5019585)
                && a.code() == VEX_Vpsllq_ymm_ymm_xmmm128)
            || (playback() && ip == 0x53f92d2 && a.code() == VEX_Vpackuswb_ymm_ymm_ymmm256))
        || ops.iter().any(|i| {
            i.op0_kind() == OpKind::NearBranch64
                && (a.ip() + 1..b.next_ip()).contains(&i.near_branch_target())
        })
    {
        return None;
    }
    if a.mnemonic() == Vpmovmskb {
        // The second destination is overwritten by POPCNT, which also
        // defines the arithmetic flags. Preserve both input lanes.
        if a.code() != VEX_Vpmovmskb_r32_ymm
            || a.op0_register() != Register::EAX
            || a.op1_register() != Register::YMM1
            || b.code() != Popcnt_r32_rm32
            || b.op0_register() != Register::EDX
            || b.op1_register() != Register::EAX
            || !registers(b)
            || code[mid..end] != expected[mid..end]
            || !std::is_x86_feature_detected!("popcnt")
        {
            return None;
        }
        let mut stub = vec![
            0x48, 0x83, 0xec, 0x20, // sub rsp,32
            0xc5, 0xfc, 0x11, 0x0c, 0x24, // vmovups [rsp],ymm1
            0xc5, 0xf9, 0xd7, 0xc1, // vpmovmskb eax,xmm1
            0xc4, 0xe3, 0x7d, 0x19, 0xc9, 1, // vextractf128 xmm1,ymm1,1
            0xc5, 0xf9, 0xd7, 0xd1, // vpmovmskb edx,xmm1
            0xc5, 0xfc, 0x10, 0x0c, 0x24, // vmovups ymm1,[rsp]
            0x48, 0x83, 0xc4, 0x20, // add rsp,32
            0xc1, 0xe2, 0x10, 0x09, 0xd0, // shl edx,16 / or eax,edx
        ];
        stub.extend_from_slice(&code[mid..end]);
        stub.push(0xc3);
        return Some((end, stub));
    }
    let mut stub = if matches!(a.mnemonic(), Tzcnt | Lzcnt) {
        integer::lower(a, m)?
    } else {
        vector_native::register_op(a)?
    };
    let old = &code[mid..end];
    let new = &expected[mid..end];
    // Keep the existing pair of adds together. Taking just the first
    // would leave another untranslatable four-byte instruction behind.
    if a.mnemonic() == Vpackuswb {
        let c = ops.get(idx + 2)?;
        let limit = c.next_ip() as usize;
        if limit - a.ip() as usize > 15
            || code[mid..limit] != expected[mid..limit]
            || ops.iter().any(|i| {
                i.op0_kind() == OpKind::NearBranch64
                    && (c.ip()..c.next_ip()).contains(&i.near_branch_target())
            })
        {
            return None;
        }
        for add in [b, c] {
            if add.code() != VEX_Vpaddd_ymm_ymm_ymmm256
                || !registers(add)
                || allowed.binary_search(&(rva + add.ip() as u32)).is_err()
            {
                return None;
            }
            stub.extend(vector_native::register_op(add)?);
        }
        stub.push(0xc3);
        return Some((limit, stub));
    }
    // The first shift in each loop precedes a four-byte sign-extending
    // read. Decode the read at its original PC and keep its width and order.
    if a.mnemonic() == Vpsllq {
        if b.code() != VEX_Vpmovsxbq_ymm_xmmm32
            || b.memory_base() != Register::RIP
            || old != new
            || allowed.binary_search(&(rva + mid as u32)).is_err()
        {
            return None;
        }
        stub.extend(super::super::memory::lower(b, address + mid, m)?);
        return Some((end, stub));
    }
    // The sound mask starts with a four-byte all-ones vector. Its
    // successor reads exactly 32 unaligned bytes and observes that vector.
    // Lower both in order, sharing the return in the memory stub.
    if playback()
        && matches!(
            (ip, b.memory_base()),
            (0x545033f | 0x6abb68 | 0x43d5460 | 0xfbe210, Register::RSI)
                | (0x5768de, Register::RDI)
        )
        && a.code() == VEX_Vpcmpeqd_ymm_ymm_ymmm256
        && b.code() == VEX_Vpcmpeqw_ymm_ymm_ymmm256
        && b.memory_index() == Register::None
        && b.memory_displacement64() == 0xb4
        && old == new
        && allowed.binary_search(&(rva + mid as u32)).is_ok()
    {
        stub.extend(super::super::memory::lower(b, address + mid, m)?);
        return Some((end, stub));
    }
    if old != new
        && ip == 0x35d1ce2
        && b.code() == Tzcnt_r32_rm32
        && registers(b)
        && new.starts_with(&[15, 11])
        && old[2..] == new[2..]
        && allowed.binary_search(&(rva + mid as u32)).is_ok()
    {
        stub.extend(integer::lower(b, m)?);
    } else if ip == 0xcc843b
        && b.code() == VEX_Vpbroadcastq_ymm_xmmm64
        && b.memory_base() == Register::RIP
        && super::super::native::replacement(b, old).is_some_and(|s| &s[..old.len()] == new)
    {
        stub.extend(super::super::memory::load(
            b,
            address + mid,
            VEX_Vbroadcastsd_ymm_m64,
            b.op0_register(),
            8,
        )?);
    } else if old != new {
        let prepared_or = playback() && ip == 0x28f6d4a && b.mnemonic() == Vpor;
        if !registers(b)
            || !(matches!(b.mnemonic(), Vextracti128 | Vinserti128 | Vpxor | Vpand) || prepared_or)
            || !super::super::native::replacement(b, old).is_some_and(|s| &s[..old.len()] == new)
        {
            return None;
        }
        stub.extend_from_slice(new);
    } else if playback()
        && matches!(ip, 0x1355335 | 0x53f91f3)
        && a.mnemonic() == Vpaddb
        && b.code() == VEX_Vpunpckhdq_ymm_ymm_ymmm256
        && registers(b)
        && allowed.binary_search(&(rva + mid as u32)).is_ok()
    {
        stub.extend(vector_native::unpack(b, old)?);
    } else if playback() && ip == 0x55d4fd1 && a.mnemonic() == Vpcmpeqd && b.mnemonic() == Nop {
        // The entire alignment NOP is consumed by the call and its padding.
    } else if ip == 0x576491f
        && b.code() == VEX_Shrx_r32_rm32_r32
        && registers(b)
        && allowed.binary_search(&(rva + mid as u32)).is_ok()
    {
        stub.extend(integer::lower(b, m)?);
    } else if ((ip == 0x13f58df
        && b.op0_register() == Register::RAX
        && b.memory_displacement64() == 0xae0)
        || (playback()
            && ip == 0x3783df
            && a.mnemonic() == Vpcmpeqd
            && b.op0_register() == Register::R14
            && b.memory_displacement64() == 0x90))
        && b.code() == Lea_r64_m
        && b.memory_base() == Register::RSP
        && b.memory_index() == Register::None
        && !b.has_segment_prefix()
    {
        // Account for the return address pushed by CALL.
        let mut op = *b;
        op.set_memory_displacement64(b.memory_displacement64() + 8);
        let mut enc = Encoder::new(64);
        enc.encode(&op, 0).ok()?;
        stub.extend(enc.take_buffer());
    } else if playback()
        && matches!(
            (ip, b.code(), b.memory_base(), b.memory_index_scale()),
            (
                0x24f9ae5 | 0x5136608 | 0x554f8ff | 0x31a243,
                Cmp_rm32_r32,
                Register::RDI,
                8
            ) | (0x4e89a48, Cmp_rm8_r8, Register::RDI, 2)
                | (0x2a58f25, Cmp_rm32_r32, Register::R11, 4)
                | (0x4f80d8c, Cmp_rm32_r32, Register::R11, 8)
                | (0x68b1fa, Cmp_rm32_r32, Register::RSI, 8)
        )
        && a.mnemonic() == Tzcnt
        && b.memory_index() == a.op0_register().full_register()
        && b.memory_displacement64() == 16
        && !b.has_segment_prefix()
    {
        stub.extend_from_slice(old);
    } else if (matches!(
        (ip, b.code(), b.memory_base()),
        (0x29b70b, Mov_r64_rm64, Register::RBP)
            | (0x1cbb4b7, Mov_rm16_imm16, Register::RSI)
            | (0x20d8256, Mov_rm32_imm32, Register::RSI)
            | (0x58a42bd, Mov_rm64_r64, Register::RSI)
            | (
                0x44b6543 | 0x5b9acda,
                VEX_Vmovdqu_ymmm256_ymm,
                Register::RCX
            )
    ) || (playback()
        && ip == 0x4a8b73
        && b.code() == VEX_Vmovdqu_ymmm256_ymm
        && b.memory_base() == Register::RCX
        && b.memory_displacement64() == 0x13a0))
        && b.memory_index() == Register::None
        && !b.has_segment_prefix()
    {
        stub.extend_from_slice(old);
    } else if plain(b)
        || (playback() && ip == 0x7d15da && b.mnemonic() == Vcvtsi2sd && registers(b))
    {
        stub.extend_from_slice(old);
    } else if b.cpuid_features() == [CpuidFeature::AVX2]
        && registers(b)
        && matches!(
            b.mnemonic(),
            Vpaddq
                | Vpaddd
                | Vpaddb
                | Vpsubd
                | Vpcmpeqd
                | Vpackssdw
                | Vpsadbw
                | Vpackuswb
                | Vpsrlw
                | Vpsrld
                | Vpermq
                | Vpshufb
        )
        && allowed.binary_search(&(rva + mid as u32)).is_ok()
    {
        stub.extend(vector_native::register_op(b)?);
    } else if matches!(
        ip,
        0x424885
            | 0x4a04cb
            | 0xef9dbe
            | 0x19c8796
            | 0x505f247
            | 0x5099d04
            | 0x513654e
            | 0x5192eea
            | 0x528908d
            | 0x529100d
            | 0x53152d7
    ) && matches!(b.code(), Cmp_rm32_r32 | Movzx_r32_rm8 | Mov_r32_rm32)
        && !b.has_segment_prefix()
        && matches!(b.memory_base(), Register::RDI | Register::R11)
    {
        stub.extend_from_slice(old);
    } else if matches!(ip, 0x3a6ca00 | 0x51b60e7)
        && b.code() == Lea_r64_m
        && b.memory_base() == Register::RIP
    {
        let abs = (address as u64).wrapping_add(b.ip_rel_memory_address());
        let mut enc = Encoder::new(64);
        enc.encode(&Ins::with2(Mov_r64_imm64, b.op0_register(), abs).ok()?, 0)
            .ok()?;
        stub.extend(enc.take_buffer());
    } else {
        return None;
    }
    stub.push(0xc3);
    Some((end, stub))
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::ALL;
    use super::*;

    fn emits(code: &[u8], expected: &[u8], ip: u32, allowed: &[u32]) -> bool {
        let ops = Decoder::new(64, code, DecoderOptions::NONE)
            .into_iter()
            .collect::<Vec<_>>();
        lower(0, ip, &ops, 0, code, expected, allowed, ALL).is_some()
    }

    #[test]
    fn short_compare_rejects_an_interior_entry_changed_partner_or_stack_write() {
        let mut bytes = vec![0xc5, 0xfd, 0x76, 0xc0, 0x83, 0xc0, 1];
        assert!(emits(&bytes, &bytes, 0, &[0]));
        assert!(!emits(&bytes, &bytes, 0xb53888, &[0xb53888]));
        let mut changed = bytes.clone();
        changed[6] ^= 1;
        assert!(!emits(&bytes, &changed, 0, &[0]));
        bytes[5] = 0xc4;
        assert!(!emits(&bytes, &bytes, 0, &[0]));
        bytes[5] = 0xc0;
        bytes.extend([0x75, 0xfb]); // JNE back to the second instruction.
        assert!(!emits(&bytes, &bytes, 0, &[0]));
    }

    #[test]
    fn sound_mask_needs_both_starts_unchanged_memory_and_no_interior_entry() {
        let ip = 0x545033f;
        let sites = [ip, ip + 4];
        let bytes = [
            0xc5, 0xfd, 0x76, 0xc0, 0xc5, 0xfd, 0x75, 0x8e, 0xb4, 0, 0, 0,
        ];
        assert_eq!(emits(&bytes, &bytes, ip, &sites), playback());
        assert!(!emits(&bytes, &bytes, ip, &sites[..1]));
        assert!(!emits(&bytes, &bytes, ip + 1, &[ip + 1, ip + 5]));
        let mut changed = bytes;
        changed[8] += 1;
        assert!(!emits(&bytes, &changed, ip, &sites));
        assert!(!emits(&changed, &changed, ip, &sites));
        let mut branch = bytes.to_vec();
        branch.extend([0x75, 0xf6]);
        assert!(!emits(&branch, &branch, ip, &sites));
    }

    #[test]
    fn short_shift_needs_the_original_read_and_no_jump_into_it() {
        let ip = 0x5018015;
        let sites = [ip, ip + 4];
        let bytes = [
            0xc5, 0xf5, 0xf3, 0xec, 0xc4, 0xe2, 0x7d, 0x22, 0x0d, 0, 0, 0, 0,
        ];
        assert_eq!(emits(&bytes, &bytes, ip, &sites), playback());
        assert!(!emits(&bytes, &bytes, ip, &sites[..1]));
        let mut changed = bytes;
        changed[10] = 1;
        assert!(!emits(&bytes, &changed, ip, &sites));
        let mut branch = bytes.to_vec();
        branch.extend([0x75, 0xf5]);
        assert!(!emits(&branch, &branch, ip, &sites));
    }

    #[test]
    fn packed_bytes_keep_both_adds_and_decline_a_branch_to_the_last() {
        let ip = 0x53f92d2;
        let sites = [ip, ip + 4, ip + 8];
        let bytes = [
            0xc5, 0xfd, 0x67, 0xc1, 0xc5, 0xfd, 0xfe, 0xc4, 0xc5, 0xd5, 0xfe, 0xc0,
        ];
        assert_eq!(emits(&bytes, &bytes, ip, &sites), playback());
        assert!(!emits(&bytes, &bytes, ip, &sites[..2]));
        let mut branch = bytes.to_vec();
        branch.extend([0x75, 0xfa]);
        assert!(!emits(&branch, &branch, ip, &sites));
    }

    #[test]
    fn two_missing_register_operations_need_both_boundaries() {
        let code = [0xc5, 0xfd, 0x76, 0xc0, 0xc5, 0xfd, 0xd4, 0xc1];
        assert!(!emits(&code, &code, 0, &[0]));
        if blocks() {
            assert!(emits(&code, &code, 0, &[0, 4]));
        }
    }
}
