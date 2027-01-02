//! Additional entry points outside the x64 unwind table. Each candidate
//! needs a direct call decoded from a runtime function, a second decode
//! from the target and the same instruction boundary as the image walk.
//! Stop at the first return. Only verified instruction pairs may share a call.
use super::*;
use iced_x86::{FlowControl, InstructionInfoFactory, OpAccess};
use std::ops::Range;

pub(super) fn file_code(p: &PreparedImage, range: Range<u32>) -> Option<&[u8]> {
    let section = p.info.sections.iter().find(|s| {
        s.characteristics & 0xa200_0020 == 0x2000_0020
            && s.rva <= range.start
            && range.start < range.end
            && range.end - s.rva <= s.virtual_size.min(s.file_size)
    })?;
    let off = section.file_offset as usize + (range.start - section.rva) as usize;
    p.bytes.get(off..off + range.len())
}

pub(super) fn row_at(table: &[u8], ip: u32) -> usize {
    let mut lo = 0;
    let mut hi = table.len() / 12;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if layout::read_u32(table, mid * 12 + 4).unwrap() <= ip {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo * 12
}

// Only the immutable code is needed to prove a reference. A byte that
// happens to look like a CALL in data or in an operand is insufficient.
fn caller(p: &PreparedImage, table: &[u8], at: u32, dest: u32) -> bool {
    let row = row_at(table, at);
    let Some(start) = layout::read_u32(table, row) else {
        return false;
    };
    if start > at || at - start > 65536 {
        return false;
    }
    let end = layout::read_u32(table, row + 4).unwrap();
    let Some(code) = file_code(p, start..end) else {
        return false;
    };
    for i in Decoder::with_ip(64, code, u64::from(start), DecoderOptions::NONE) {
        if i.is_invalid() {
            return false;
        }
        if i.ip() >= u64::from(at) {
            return i.ip() == u64::from(at)
                && i.is_call_near()
                && i.near_branch_target() == u64::from(dest);
        }
    }
    false
}

fn through_return(bytes: &[u8], info: &mut InstructionInfoFactory) -> Option<usize> {
    for i in Decoder::new(64, bytes, DecoderOptions::NONE) {
        if i.code() == Retnq {
            return Some(i.next_ip() as usize);
        }
        if i.is_invalid()
            || !matches!(
                i.flow_control(),
                FlowControl::Next | FlowControl::ConditionalBranch
            )
            || i.is_stack_instruction()
            || info.info(&i).used_registers().iter().any(|r| {
                r.register().full_register() == Register::RSP
                    && !matches!(r.access(), OpAccess::Read | OpAccess::CondRead)
            })
        {
            return None;
        }
    }
    None
}

// Allow only exact substitutions already made by native::replacement.
pub(super) fn matches_prepared(code: &[u8], expected: &[u8]) -> bool {
    code.len() == expected.len()
        && Decoder::new(64, code, DecoderOptions::NONE)
            .into_iter()
            .all(|i| {
                let r = i.ip() as usize..i.next_ip() as usize;
                let old = &code[r.clone()];
                let new = &expected[r];
                old == new
                    || (operands()
                        && matches!(i.mnemonic(), Mnemonic::Lzcnt | Mnemonic::Tzcnt)
                        && new.starts_with(&[0x0f, 0x0b])
                        && new[2..] == old[2..])
                    || super::super::native::replacement(&i, old)
                        .is_some_and(|b| &b[..old.len()] == new)
            })
}

/// # Safety
/// Same private image and verified table as the parent installer.
pub(super) unsafe fn install(
    base: usize,
    p: &PreparedImage,
    bytes: &[u8],
    table: &[u8],
    plan: &mut Candidates,
    m: Missing,
    stats: &mut Stats,
) {
    // The existing hand-verified routines have their own rules, including
    // displaced pairs and queued writes which are not yet visible in memory.
    let hash = &p.original_hash;
    let mut reserved = Vec::new();
    if let Some((leaves, math, _)) = crate::hooks::loading_leaves(hash) {
        reserved.extend(leaves);
        reserved.push(math);
    }
    reserved.extend(crate::hooks::worker_leaves(hash).into_iter().flatten());
    reserved.extend(crate::hooks::memory_leaves(hash).into_iter().flatten());
    reserved.extend(crate::hooks::loop_leaves(hash).into_iter().flatten());
    reserved.extend(crate::hooks::intro_leaves(hash).into_iter().flatten());
    reserved.extend(crate::hooks::memory_vectors(hash).into_iter().flatten());
    if operands()
        && let Some(blocks) = crate::hooks::operand_blocks(hash)
    {
        let additional = crate::hooks::scene_blocks(hash).filter(|_| scene());
        let play_blocks = crate::hooks::play_blocks(hash).filter(|_| play());
        let stream_blocks = crate::hooks::stream_blocks(hash).filter(|_| stream());
        let gameplay = crate::hooks::gameplay_blocks(hash).filter(|_| super::blocks());
        let playback = crate::hooks::playback_blocks(hash).filter(|_| super::playback());
        for range in blocks
            .into_iter()
            .chain(additional.into_iter().flatten())
            .chain(play_blocks.into_iter().flatten())
            .chain(stream_blocks.into_iter().flatten())
            .chain(gameplay.into_iter().flatten())
            .chain(playback.into_iter().flatten())
        {
            let from = plan.rvas.partition_point(|&ip| ip < range.start);
            let to = plan.rvas.partition_point(|&ip| ip < range.end);
            let Some(bound) = layout::read_u32(table, row_at(table, range.start)) else {
                continue;
            };
            if range.end > bound
                || from == to
                || reserved
                    .iter()
                    .any(|r| range.start < r.end && range.end > r.start)
            {
                continue;
            }
            let Some((code, expected)) = verified_leaf(base, p, bytes, range.clone()) else {
                continue;
            };
            if !matches_prepared(code, expected) {
                continue;
            }
            // SAFETY: disjoint, hash-bound blocks with verified bytes,
            // boundaries and the original image walk's candidate set.
            unsafe {
                translate(
                    base + range.start as usize,
                    range.start,
                    code,
                    expected,
                    0,
                    &plan.rvas[from..to],
                    false,
                    m,
                    stats,
                )
            };
            reserved.push(range);
        }
    }
    let mut info = InstructionInfoFactory::new();
    let mut calls = std::mem::take(&mut plan.calls);
    calls.sort_unstable();
    let mut sites = &plan.rvas[..];
    let mut rest = &calls[..];
    while let Some(&(start, _)) = rest.first() {
        let (refs, next) = rest.split_at(rest.partition_point(|&(target, _)| target == start));
        rest = next;
        sites = &sites[sites.partition_point(|&ip| ip < start)..];
        let Some(&first) = sites.first() else { break };
        let row = row_at(table, start);
        let Some(bound) = layout::read_u32(table, row) else {
            break;
        };
        let limit = bound
            .min(start.saturating_add(4096))
            .min(next.first().map_or(bound, |p| p.0));
        if first >= limit || !refs.iter().any(|&(_, at)| caller(p, table, at, start)) {
            continue;
        }
        let Some(window) = file_code(p, start..limit) else {
            continue;
        };
        let Some(len) = through_return(window, &mut info) else {
            continue;
        };
        let end = start + len as u32;
        if first >= end || reserved.iter().any(|r| start < r.end && end > r.start) {
            continue;
        }
        let Some((code, expected)) = verified_leaf(base, p, bytes, start..end) else {
            continue;
        };
        if code != expected && !matches_prepared(code, expected) {
            continue;
        }
        let allowed = &sites[..sites.partition_point(|&ip| ip < end)];
        // SAFETY: verified, disjoint, unstarted code. No short operation
        // may displace a neighbor outside a separately authorized range.
        unsafe {
            translate(
                base + start as usize,
                start,
                code,
                expected,
                0,
                allowed,
                false,
                m,
                stats,
            )
        };
        stats.direct_leaves += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stop_at_return_and_decline_unproven_call_or_stack_work() {
        let mut info = InstructionInfoFactory::new();
        assert_eq!(through_return(&[0x90, 0xc3, 0x55], &mut info), Some(2));
        for code in [
            &[0x90][..],
            &[0x55, 0xc3],
            &[0x48, 0x89, 0xc4, 0xc3],
            &[0x48, 0x83, 0xec, 8, 0xc3],
            &[0xe8, 0, 0, 0, 0, 0xc3],
            &[0xff, 0xe0, 0xc3],
            &[0x0f, 0x0b, 0xc3],
            &[0xcc, 0xc3],
        ] {
            assert_eq!(through_return(code, &mut info), None);
        }
        let code = [0xc4, 0xe2, 0x79, 0x18, 0xc1, 0xc3];
        let mut expected = code;
        expected[1] ^= 1;
        assert!(!matches_prepared(&code, &expected));
        assert!(!matches_prepared(&code, &code[..4]));
        let table = [10u32, 20, 0, 25, 30, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        for (ip, at) in [
            (0, 0),
            (10, 0),
            (19, 0),
            (20, 12),
            (24, 12),
            (25, 12),
            (30, 24),
        ] {
            assert_eq!(row_at(&table, ip), at);
        }
    }
}
