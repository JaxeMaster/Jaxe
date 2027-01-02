//! Profile-guided leaf coverage beyond the first return. The offline index
//! caches complete regions, not generated code or addresses from users.
//! It is valid only for the immutable main image accepted by install().
use super::super::{fma_native, half};
use super::*;
use iced_x86::{FlowControl, InstructionInfoFactory, OpAccess};

// Sorted (entry RVA, size). Derived from executable gaps in the approved
// image. Check external references, relocations, switch destinations and
// interior targets offline before extending this cache. Never infer an
// entry just from alignment or padding. Indirect exits end a path. A
// verified switch arm gets its own entry, never a speculative fallthrough.
const REGIONS: &[(u32, u32)] = &[
    (0x545a0, 65),
    (0x126da0, 76),
    (0x157c40, 138),
    (0x158420, 138),
    (0x1786d0, 113),
    (0x19a7d0, 56),
    (0x341430, 283),
    (0x42eae0, 108),
    (0x4d8ad0, 51),
    (0x4f1e10, 142),
    (0x5c84c0, 81),
    (0x6a7e20, 69),
    (0x6a7e70, 113),
    (0x6a7fe0, 126),
    (0x7404a0, 117),
    (0x812300, 110),
    (0x8a7ca0, 78),
    (0x9b3630, 15),
    (0xaa6c70, 50),
    (0xad0940, 125),
    (0xb1d310, 85),
    (0xbccb60, 125),
    (0x1338700, 65),
    (0x15a6af0, 119),
    (0x1637000, 109),
    (0x1ba5130, 193),
    (0x1fb5000, 44),
    (0x1fb5060, 39),
    (0x2065a50, 80),
    (0x2067120, 80),
    (0x20a5090, 90),
    (0x20a5270, 90),
    (0x21ecc50, 53),
    (0x21efa00, 53),
    (0x21f7820, 53),
    (0x25e0bb0, 22),
    (0x2735310, 53),
    (0x2737520, 53),
    (0x273d020, 119),
    (0x273ebe0, 119),
    (0x2972500, 127),
    (0x29782c0, 127),
    (0x2adfb90, 59),
    (0x2cfe950, 53),
    (0x2db7b50, 127),
    (0x2e29410, 53),
    (0x2e31070, 53),
    (0x3026220, 211),
    (0x3519540, 126),
    (0x35ca2e0, 111),
    (0x3800460, 53),
    (0x3806c30, 53),
    (0x3922460, 127),
    (0x39226e0, 127),
    (0x3922c60, 127),
    (0x3923a30, 53),
    (0x392dd40, 119),
    (0x3939850, 119),
    (0x393aca0, 119),
    (0x393c020, 119),
    (0x395bba0, 127),
    (0x395cc30, 127),
    (0x3ad6390, 316),
    (0x3afa4a0, 53),
    (0x3bf4730, 53),
    (0x3d1cf20, 119),
    (0x3d339f0, 119),
    (0x3d41470, 119),
    (0x3d77c30, 127),
    (0x3d7ec60, 53),
    (0x3d90740, 53),
    (0x3e6dcb0, 53),
    (0x3f58080, 140),
    (0x3f6a2b0, 127),
    (0x3f6a340, 127),
    (0x3f6a640, 127),
    (0x3f6b390, 53),
    (0x3f73550, 119),
    (0x3f76240, 53),
    (0x3f7b040, 127),
    (0x3f97e90, 127),
    (0x3f9b6c0, 119),
    (0x3f9f070, 119),
    (0x3f9fb90, 53),
    (0x3fc8f80, 119),
    (0x3fcfba0, 53),
    (0x3fd2730, 119),
    (0x3ff0df0, 119),
    (0x3ffddd0, 53),
    (0x4112c10, 130),
    (0x4114240, 130),
    (0x47f13e0, 126),
    (0x47fe5e0, 186),
    (0x4de7c70, 100),
    (0x4e1b5b0, 121),
    (0x4e75080, 123),
    (0x4eb7f90, 162),
    (0x4ee7970, 83),
    (0x4f1b410, 116),
    (0x4fa6f40, 73),
    (0x4fce570, 144),
    (0x4fd3960, 130),
    (0x50038f0, 53),
    (0x5003930, 127),
    (0x50039b0, 119),
    (0x50075c0, 109),
    (0x501bbd0, 118),
    (0x507f9a0, 130),
    (0x50b9e50, 14),
    (0x510d090, 56),
    (0x510ec40, 252),
    (0x512ee70, 369),
    (0x5136310, 102),
    (0x51993f0, 53),
    (0x51a97f0, 202),
    (0x520a560, 130),
    (0x52533b0, 145),
    (0x5297ab0, 36),
    (0x52b6800, 97),
    (0x52fb650, 160),
    (0x5315440, 130),
    (0x53159e0, 130),
    (0x5353900, 33),
    (0x5413120, 196),
    (0x54bfc10, 134),
    (0x5530d30, 147),
    (0x55a9b70, 53),
    (0x55be460, 45),
    (0x55c0a30, 199),
    (0x55c2540, 119),
    (0x55c2640, 119),
    (0x55c4100, 157),
    (0x55d30b0, 275),
    (0x55d5780, 134),
    (0x56b56d0, 108),
];

// Reachability is independent of the image walk. A return ends only its
// own path. Require a second decode at the same boundaries, including
// backwards edges. A tail transfer outside the region is never followed.
pub(super) fn reachable(code: &[u8], info: &mut InstructionInfoFactory) -> Option<Vec<Ins>> {
    if code.is_empty() || code.len() > 4096 {
        return None;
    }
    let ops: Vec<_> = Decoder::new(64, code, DecoderOptions::NONE)
        .into_iter()
        .collect();
    let mut seen = vec![false; ops.len()];
    let mut work = vec![0usize];
    while let Some(idx) = work.pop() {
        let i = ops.get(idx)?;
        if std::mem::replace(&mut seen[idx], true) {
            continue;
        }
        if i.code() == Retnq {
            continue;
        }
        if i.is_invalid()
            || i.is_stack_instruction()
            || (i.memory_base() == Register::RSP && (i.memory_displacement64() as i64) < 0)
            || info.info(i).used_registers().iter().any(|r| {
                r.register().full_register() == Register::RSP
                    && !matches!(r.access(), OpAccess::Read | OpAccess::CondRead)
            })
        {
            return None;
        }
        match i.flow_control() {
            FlowControl::Next => work.push(idx + 1),
            FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch
                if i.op0_kind() == OpKind::NearBranch64 =>
            {
                if i.flow_control() == FlowControl::ConditionalBranch {
                    work.push(idx + 1);
                }
                let target = i.near_branch_target();
                if target < code.len() as u64 {
                    work.push(ops.binary_search_by_key(&target, Ins::ip).ok()?);
                }
            }
            FlowControl::IndirectBranch => {}
            _ => return None,
        }
    }
    let mut live = Vec::new();
    for (i, reached) in ops.into_iter().zip(seen) {
        if reached {
            live.push(i);
        } else if i.mnemonic() != Mnemonic::Nop {
            return None;
        }
    }
    Some(live)
}

pub(super) fn queue(
    stats: &mut Stats,
    i: &Ins,
    addr: usize,
    original: &[u8],
    prepared: &[u8],
    m: Missing,
) {
    // A CALL fits entirely inside one known instruction. No short
    // pairing, displaced successor, indexed stack access or new store.
    if i.len() < 5 || i.has_segment_prefix() || i.memory_base() == Register::RSP {
        return;
    }
    let count = i.mnemonic() == Mnemonic::Tzcnt;
    if count {
        if !m.tzcnt || prepared[..2] != [0x0f, 0x0b] || prepared[2..] != original[2..] {
            return;
        }
    } else if original != prepared {
        return;
    }
    let stub = match i.cpuid_features() {
        [CpuidFeature::FMA] if m.fma => {
            if i.op2_kind() == OpKind::Memory {
                stats.operands.record_operand(i, addr, m, prepared);
            } else {
                stats.fma.record(addr, prepared, i);
            }
            return;
        }
        [CpuidFeature::F16C] if m.f16c && i.mnemonic() == Mnemonic::Vcvtph2ps => {
            if let Some(op) = half::describe(i) {
                let mut out = Vec::new();
                fma_native::entry(&mut out, op);
                stats.halves.record(addr, prepared, &out);
            }
            return;
        }
        [CpuidFeature::AVX2]
            if matches!(
                i.mnemonic(),
                Mnemonic::Vpbroadcastb | Mnemonic::Vpbroadcastd
            ) =>
        {
            if i.op1_kind() == OpKind::Memory {
                stats.operands.record_operand(i, addr, m, prepared);
                return;
            }
            vector_native::register_op(i)
        }
        [CpuidFeature::BMI1 | CpuidFeature::BMI2]
            if matches!(
                i.mnemonic(),
                Mnemonic::Bextr
                    | Mnemonic::Shlx
                    | Mnemonic::Andn
                    | Mnemonic::Rorx
                    | Mnemonic::Tzcnt
            ) =>
        {
            if (0..i.op_count()).any(|j| i.op_kind(j) == OpKind::Memory) {
                stats.operands.record_operand(i, addr, m, prepared);
                return;
            }
            integer::lower(i, m)
        }
        _ => return,
    };
    if let Some(mut bytes) = stub {
        bytes.push(0xc3);
        stats.operands.record(addr, prepared, &bytes);
    }
}

// SAFETY: invoked after all prior plans have been installed, while this
// private main image still cannot execute. Recheck each entire site against
// the prepared image. Never redirect a previous call or its displaced tail.
pub(super) unsafe fn install(
    base: usize,
    p: &PreparedImage,
    bytes: &[u8],
    table: &[u8],
    plan: &Candidates,
    m: Missing,
) -> (usize, usize) {
    if !enabled() || p.info.is_dll() || !crate::hooks::legacy_functions(&p.original_hash) {
        return (0, 0);
    }
    let mut extra = Stats::default();
    let mut info = InstructionInfoFactory::new();
    for &(start, len) in REGIONS {
        let end = start + len;
        let row = leaves::row_at(table, start);
        if layout::read_u32(table, row).is_none_or(|bound| end > bound) {
            continue;
        }
        let from = plan.rvas.partition_point(|&ip| ip < start);
        let to = plan.rvas.partition_point(|&ip| ip < end);
        if from == to {
            continue;
        }
        let Some(code) = leaves::file_code(p, start..end) else {
            continue;
        };
        let Some(offset) = p.info.rva_to_file_offset(start) else {
            continue;
        };
        let Some(expected) = bytes.get(offset as usize..offset as usize + code.len()) else {
            continue;
        };
        if !leaves::matches_prepared(code, expected) {
            continue;
        }
        let Some(ops) = reachable(code, &mut info) else {
            continue;
        };
        let mut live = vec![0; code.len()];
        if read_checked((base + start as usize) as u64, &mut live).is_none() {
            continue;
        }
        for op in ops {
            let at = start + op.ip() as u32;
            let r = op.ip() as usize..op.next_ip() as usize;
            if plan.rvas[from..to].binary_search(&at).is_err()
                || live[r.clone()] != expected[r.clone()]
            {
                continue;
            }
            queue(
                &mut extra,
                &op,
                base + at as usize,
                &code[r.clone()],
                &expected[r],
                m,
            );
        }
    }
    // SAFETY: sorted disjoint regions, no cross-site replacement and
    // original bytes verified again at installation by each plan.
    unsafe { extra.finish_fma() };
    (
        extra.fused_registers + extra.memory_ops + extra.half_registers,
        extra.skipped,
    )
}

pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    playback()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_GAPS").is_ok_and(|s| s.trim() == "0"))
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::ALL;
    use super::*;

    #[test]
    fn gap_plan_requires_missing_feature_original_bytes_and_complete_instruction() {
        let code = [0xc4, 0xe2, 0x71, 0xf7, 0xc0]; // SHLX eax,eax,ecx
        let i = Decoder::new(64, &code, DecoderOptions::NONE).decode();
        assert_eq!(i.mnemonic(), Mnemonic::Shlx);
        let mut no_bmi2 = ALL;
        no_bmi2.bmi.bmi2 = false;
        for (m, bytes, want) in [(ALL, code, 1), (ALL, [0x90; 5], 0), (no_bmi2, code, 0)] {
            let mut s = Stats::default();
            queue(&mut s, &i, 0, &code, &bytes, m);
            assert_eq!(s.operands.len_for_test(), want);
        }
        let short = [0xf3, 0x0f, 0xbc, 0xc1]; // TZCNT eax,ecx
        let i = Decoder::new(64, &short, DecoderOptions::NONE).decode();
        let mut s = Stats::default();
        queue(&mut s, &i, 0, &short, &[0x0f, 0x0b, 0xbc, 0xc1], ALL);
        assert_eq!(s.operands.len_for_test(), 0);
    }
    fn walk(code: &[u8]) -> Option<Vec<Ins>> {
        reachable(code, &mut InstructionInfoFactory::new())
    }

    #[test]
    fn branch_past_early_return_reaches_the_other_arm_once() {
        // JZ to a second path, one early return and a back edge.
        let ops = walk(&[0x74, 1, 0xc3, 0x90, 0xeb, 0xfc]).unwrap();
        assert_eq!(ops.iter().map(Ins::ip).collect::<Vec<_>>(), [0, 2, 3, 4]);
        assert_eq!(walk(&[0xeb, 1, 0x90, 0xc3]).unwrap().len(), 2);
        for pair in REGIONS.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0);
        }
    }

    #[test]
    fn gaps_decline_interior_edges_calls_stack_writes_and_unreachable_code() {
        for code in [
            &[0x74, 1, 0x31, 0xc0, 0xc3][..],
            &[0x90],
            &[0xc3, 0x31, 0xc0, 0xc3],
            &[0x50, 0x58, 0xc3],
            &[0x48, 0x89, 0xc4, 0xc3],
            &[0x8b, 0x44, 0x24, 0xf8, 0xc3],
            &[0xe8, 0, 0, 0, 0, 0xc3],
            &[0xff, 0xe0, 0x31, 0xc0, 0xc3],
            &[0x0f],
        ] {
            assert!(walk(code).is_none(), "{code:x?}");
        }
    }
}
