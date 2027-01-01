//! Only the approved main image reaches these pairs. The first pass
//! recorded the short instruction and a second decode verified the
//! enclosing code. Never cross an incoming branch to the second slot.
use super::*;
use std::ops::Range;

fn body(i: &Ins, m: Missing) -> Option<Vec<u8>> {
    match i.mnemonic() {
        Mnemonic::Lzcnt | Mnemonic::Tzcnt => integer::lower(i, m),
        Mnemonic::Vpaddd | Mnemonic::Vpcmpeqd => vector_native::register_op(i),
        _ => None,
    }
}

pub(super) fn lower(
    ip: u32,
    ops: &[Ins],
    idx: usize,
    code: &[u8],
    expected: &[u8],
    floor: usize,
    m: Missing,
) -> Option<(Range<usize>, Vec<u8>)> {
    use crate::hooks::OperandPair::*;
    let kind = crate::hooks::operand_pair(ip)?;
    let i = &ops[idx];
    if i.len() != 4 {
        return None;
    }
    let leading = matches!(kind, ZeroBefore | AddressBefore);
    let at = if leading { idx.checked_sub(1)? } else { idx };
    let (a, b) = (ops.get(at)?, ops.get(at + 1)?);
    let start = a.ip() as usize;
    let mid = b.ip() as usize;
    let end = b.next_ip() as usize;
    if start < floor
        || !(5..=15).contains(&(end - start))
        || ops
            .iter()
            .any(|j| j.op0_kind() == OpKind::NearBranch64 && j.near_branch_target() == b.ip())
    {
        return None;
    }
    let mut stub = body(i, m)?;
    // The parent checked the translation site's original bytes or
    // exact count marker. Also verify the neighbor before copying it.
    if leading {
        let prev = &code[start..mid];
        if expected[start..mid] != *prev {
            return None;
        }
        match kind {
            ZeroBefore
                if i.mnemonic() == Mnemonic::Vpcmpeqd && matches!(prev, [0x31, 0xc9 | 0xd2]) => {}
            AddressBefore
                if i.mnemonic() == Mnemonic::Lzcnt && prev == [0x45, 0x8d, 0x64, 0x14, 0x10] => {}
            _ => return None,
        }
        let mut both = prev.to_vec();
        both.extend(stub);
        stub = both;
    } else {
        let after = &code[mid..end];
        let tail = &expected[mid..end];
        if kind == PreparedXor {
            // The image walk already changed this exact memory XOR to
            // AVX1. Its base and addressing do not depend on the stub.
            if i.mnemonic() != Mnemonic::Vpcmpeqd
                || b.code() != VEX_Vpxor_ymm_ymm_ymmm256
                || b.memory_base() != Register::RCX
                || b.memory_index() != Register::None
                || b.has_segment_prefix()
                || &super::super::native::replacement(b, after)?[..after.len()] != tail
            {
                return None;
            }
        } else {
            if tail != after {
                return None;
            }
            match kind {
                RegisterAfter
                    if i.mnemonic() == Mnemonic::Vpcmpeqd
                        && matches!(
                            after,
                            [0x83, 0xe0, 1]
                                | [0xc4, 0xe1, 0xf9, 0x6e, 0xc1]
                                | [0x48, 0xb9, 0, 0, 0, 0, 255, 255, 255, 255]
                        ) => {}
                CountAfter
                    if matches!(i.mnemonic(), Mnemonic::Lzcnt | Mnemonic::Tzcnt)
                        && matches!(
                            after,
                            [0x29, 0xca] | [0x41, 0xc1, 0xe1, 4] | [0x41, 0x89, 0xd6]
                        ) => {}
                StoreAfter
                    if i.mnemonic() == Mnemonic::Vpcmpeqd
                        && after == [0xc5, 0xfe, 0x7f, 0x86, 0xc0, 2, 0, 0] => {}
                StoreAfter
                    if i.mnemonic() == Mnemonic::Vpaddd
                        && matches!(
                            after,
                            [0xc5, 0xfe, 0x7f, 4, 0x97] | [0xc5, 0xfe, 0x7f, 0x6c, 0x97, 32]
                        ) => {}
                _ => return None,
            }
        }
        stub.extend(tail);
    }
    stub.push(0xc3);
    Some((start..end, stub))
}
