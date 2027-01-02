//! Load-time replacements in the known main executable. Use the same
//! candidate positions as the image decoder, verified by a second decode
//! from the enclosing runtime function's entry. Never scan mapped data.
use super::{CHOSEN, Missing, bmi_native, integer, read_checked, vector_native};
use crate::PreparedImage;
use iced_x86::{
    Code::*, CpuidFeature, Decoder, DecoderOptions, Encoder, Instruction as Ins, Mnemonic, OpKind,
    Register,
};
use jaxe_pe::layout::{self, dir};

#[path = "blocks.rs"]
mod block_pairs;
#[path = "gaps.rs"]
mod gaps;
#[path = "leaves.rs"]
mod leaves;
#[path = "operand_pairs.rs"]
mod operand_pairs;
#[path = "scene_pairs.rs"]
mod scene_pairs;

#[derive(Default)]
pub(crate) struct Candidates {
    rvas: Vec<u32>,
    calls: Vec<(u32, u32)>,
    extended: bool,
    halves: bool,
    integer: bool,
    vectors: bool,
    fused: bool,
}

pub(in crate::console_insn) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| !std::env::var("JAXE_LEGACY_FUNCTIONS").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn loading() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_LOADING").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn workers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    loading()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_WORKERS").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn memory_ops() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    workers()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_MEMORY").is_ok_and(|s| s.trim() == "0"))
}

pub(in crate::console_insn) fn loops() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    memory_ops()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_LOOPS").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn intro() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    loops()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_INTRO").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn simd() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    intro() && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_SIMD").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn operands() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    simd()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_OPERANDS").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn scene() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    operands()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_SCENE").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn play() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    scene() && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_PLAY").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn stream() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    play()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_STREAM").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn blocks() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    stream()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_BLOCKS").is_ok_and(|s| s.trim() == "0"))
}

pub(super) fn playback() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    blocks()
        && *ON.get_or_init(|| !std::env::var("JAXE_LEGACY_PLAYBACK").is_ok_and(|s| s.trim() == "0"))
}

impl Candidates {
    pub(super) fn new(p: &PreparedImage) -> Self {
        if !super::legacy_translation_enabled()
            || p.info.is_dll()
            || !crate::hooks::legacy_functions(&p.original_hash)
            || !enabled()
        {
            return Self::default();
        }
        let integer = !std::env::var("JAXE_LEGACY_BMI_NATIVE").is_ok_and(|s| s.trim() == "0");
        let vectors = !std::env::var("JAXE_LEGACY_VECTOR_NATIVE")
            .is_ok_and(|s| matches!(s.trim(), "0" | "basic"));
        Self {
            integer,
            vectors,
            extended: simd(),
            halves: vectors && simd() && CHOSEN.get().is_some_and(|m| m.is_some_and(|m| m.f16c)),
            fused: vectors && workers() && CHOSEN.get().is_some_and(|m| m.is_some_and(|m| m.fma)),
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, ins: &Ins) {
        use CpuidFeature::*;
        if !(self.integer || self.vectors) {
            return;
        }
        if self.extended && ins.is_call_near() {
            if let Ok(target) = u32::try_from(ins.near_branch_target())
                && target.is_multiple_of(16)
            {
                self.calls.push((target, ins.ip() as u32));
            }
            return;
        }
        let wanted = match ins.encoding() {
            iced_x86::EncodingKind::VEX => match ins.cpuid_features() {
                [AVX2] => {
                    self.vectors
                        && (ins.len() >= 5
                            || (blocks() && ins.mnemonic() == Mnemonic::Vpmovmskb)
                            || (playback()
                                && (ins.code() == VEX_Vpsllq_ymm_ymm_xmmm128
                                    || (ins.ip() == 0x53f92d2
                                        && ins.code() == VEX_Vpackuswb_ymm_ymm_ymmm256)))
                            || (play()
                                && matches!(
                                    ins.mnemonic(),
                                    Mnemonic::Vpacksswb | Mnemonic::Vpsadbw
                                ))
                            || (scene()
                                && matches!(
                                    ins.mnemonic(),
                                    Mnemonic::Vpunpckhdq | Mnemonic::Vpunpckldq
                                ))
                            || (intro()
                                && matches!(
                                    ins.mnemonic(),
                                    Mnemonic::Vpcmpgtd
                                        | Mnemonic::Vpcmpeqd
                                        | Mnemonic::Vpunpckhwd
                                        | Mnemonic::Vpunpcklwd
                                ))
                            || (self.extended
                                && matches!(ins.mnemonic(), Mnemonic::Vpaddb | Mnemonic::Vpsubd))
                            || (loading()
                                && matches!(ins.mnemonic(), Mnemonic::Vpaddd | Mnemonic::Vpaddq))
                            || (workers()
                                && matches!(
                                    ins.mnemonic(),
                                    Mnemonic::Vpackssdw | Mnemonic::Vpsubq
                                )))
                }
                [F16C] => {
                    self.halves
                        && (operands()
                            || (ins.op0_kind() == OpKind::Register
                                && ins.op1_kind() == OpKind::Register))
                }
                [FMA] => self.fused && (ins.op2_kind() == OpKind::Register || memory_ops()),
                [BMI1 | BMI2] => self.integer,
                _ => false,
            },
            _ => {
                self.integer
                    && (matches!(ins.mnemonic(), Mnemonic::Lzcnt | Mnemonic::Tzcnt)
                        || (memory_ops()
                            && ins.mnemonic() == Mnemonic::Movbe
                            && (ins.op0_kind() == OpKind::Memory
                                || (self.extended && ins.op1_kind() == OpKind::Memory))))
            }
        };
        if wanted {
            self.rvas.push(ins.ip() as u32);
        }
    }
}

fn same_function(code: &[u8], expected: &[u8], live: &[u8]) -> bool {
    if code.len() != expected.len() || live.len() != code.len() {
        return false;
    }
    if expected == live {
        return true;
    }
    Decoder::new(64, code, DecoderOptions::NONE)
        .into_iter()
        .all(|i| {
            let r = i.ip() as usize..i.next_ip() as usize;
            let old = &expected[r.clone()];
            let new = &live[r];
            old == new
                || (i.code() == Mov_r64_rm64
                    && i.len() == 9
                    && i.segment_prefix() == Register::GS
                    && i.memory_displacement64() == 0x58
                    && matches!(old,[0x65,0x48|0x4c,0x8b,m,0x25,0x58,0,0,0] if *m & 0xc7==4)
                    && new[0] == 0xe8
                    && new[5..] == [0x0f, 0x1f, 0x40, 0])
        })
}

// Preparation can convert a broadcast in an otherwise unchanged leaf.
// Accept only the exact AVX1 encoding that the image walk would emit.
fn prepared_broadcasts(code: &[u8], expected: &[u8]) -> bool {
    code.len() == expected.len()
        && Decoder::new(64, code, DecoderOptions::NONE)
            .into_iter()
            .all(|i| {
                let r = i.ip() as usize..i.next_ip() as usize;
                let old = &code[r.clone()];
                let new = &expected[r];
                old == new
                    || (i.code() == VEX_Vbroadcastss_xmm_xmm
                        && super::native::replacement(&i, old)
                            .is_some_and(|b| &b[..old.len()] == new))
            })
}

fn table(p: &PreparedImage) -> Option<&[u8]> {
    let dir = layout::data_directory_offset(&p.bytes, dir::EXCEPTION)?;
    let start = layout::read_u32(&p.bytes, dir)?;
    let len = layout::read_u32(&p.bytes, dir + 4)?;
    if len == 0 || len % 12 != 0 || start.checked_add(len)? > p.info.size_of_image {
        return None;
    }
    let offset = p.info.rva_to_file_offset(start)? as usize;
    let bytes = p.bytes.get(offset..offset + len as usize)?;
    let mut previous = 0;
    for row in bytes.chunks_exact(12) {
        let first = layout::read_u32(row, 0)?;
        let end = layout::read_u32(row, 4)?;
        if first < previous || end <= first || end > p.info.size_of_image {
            return None;
        }
        previous = end;
    }
    Some(bytes)
}

#[derive(Default, Debug)]
struct Stats {
    register: usize,
    count: usize,
    memory: usize,
    vector: usize,
    skipped: usize,
    masked: usize,
    leaf_shifts: usize,
    fused_calls: usize,
    fused_registers: usize,
    direct_fma_entries: usize,
    masked_reads: usize,
    fma: super::fma_native::Plan,
    operands: super::memory::Plan,
    memory_ops: usize,
    direct_leaves: usize,
    half_registers: usize,
    half_memory: usize,
    scene_pairs: usize,
    block_pairs: usize,
    unpacks: usize,
    halves: super::memory::Plan,
}

/// # Safety
/// Private, newly mapped main image. No title thread can run this code yet.
pub(crate) unsafe fn install(base: usize, p: &PreparedImage, bytes: &[u8], plan: &mut Candidates) {
    if plan.rvas.is_empty() || p.info.is_dll() || !crate::hooks::legacy_functions(&p.original_hash)
    {
        return;
    }
    let Some(&Some(m)) = CHOSEN.get() else { return };
    let Some(functions) = table(p) else { return };
    let started = std::time::Instant::now();
    plan.rvas.sort_unstable();
    let mut sites = &plan.rvas[..];
    let mut stats = Stats::default();
    let mut live = Vec::new();
    let vectors =
        crate::hooks::memory_vectors(&p.original_hash).filter(|_| memory_ops() && plan.vectors);
    for row in functions.chunks_exact(12) {
        let start = layout::read_u32(row, 0).unwrap();
        let end = layout::read_u32(row, 4).unwrap();
        sites = &sites[sites.partition_point(|&ip| ip < start)..];
        if sites.is_empty() {
            break;
        }
        if sites[0] >= end {
            continue;
        }
        let len = (end - start) as usize;
        let Some(section) = p.info.sections.iter().find(|s| {
            s.characteristics & 0xa200_0020 == 0x2000_0020
                && start >= s.rva
                && end - s.rva <= s.virtual_size.min(s.file_size)
        }) else {
            continue;
        };
        let off = section.file_offset as usize + (start - section.rva) as usize;
        let Some(code) = p.bytes.get(off..off + len) else {
            continue;
        };
        let Some(expected) = bytes.get(off..off + len) else {
            continue;
        };
        // Do not touch the prologue or an unsupported unwind record.
        let unwind = layout::read_u32(row, 8).unwrap();
        let Some(u) = p.info.rva_to_file_offset(unwind) else {
            continue;
        };
        let Some(header) = p.bytes.get(u as usize..u as usize + 4) else {
            continue;
        };
        if header[0] & 7 != 1 || unwind & 3 != 0 || header[1] as usize >= len {
            continue;
        }
        let address = base + start as usize;
        live.resize(len, 0);
        // A previous translation wins. Only tolerate the loader's TLS
        // rewrite, which leaves all subsequent instruction starts intact.
        if read_checked(address as u64, &mut live).is_none()
            || !same_function(code, expected, &live)
        {
            continue;
        }
        let allowed = &sites[..sites.partition_point(|&ip| ip < end)];
        // Leave the short instructions and their partners together for the
        // separately bounded vector pass. Do not lose other sites in the function.
        let filtered: Vec<_>;
        let allowed = if let Some([_, r]) = &vectors
            && start <= r.start
            && r.end <= end
        {
            filtered = allowed
                .iter()
                .copied()
                .filter(|ip| !r.contains(ip))
                .collect();
            &filtered[..]
        } else {
            allowed
        };
        let pair = crate::hooks::legacy_pairs(&p.original_hash, start..end)
            || (loading() && crate::hooks::loading_pairs(&p.original_hash, start..end))
            || (workers() && crate::hooks::worker_pairs(&p.original_hash, start..end));
        // SAFETY: the complete, unchanged function is inside the approved
        // image's non-writable executable section. No code has run.
        unsafe {
            translate(
                address,
                start,
                code,
                expected,
                header[1] as usize,
                allowed,
                pair,
                m,
                &mut stats,
            )
        };
    }
    if loading()
        && let Some((leaves, math, calls)) = crate::hooks::loading_leaves(&p.original_hash)
    {
        if plan.integer && m.bmi.bmi2 {
            for range in leaves {
                let Some(code) = leaf_bytes(base, p, bytes, range.clone()) else {
                    continue;
                };
                let before = stats.register;
                // SAFETY: two hash-bound, unchanged leaf routines with no
                // stack data. Accept SHLX only, with no displacement of neighbors.
                let allowed: Vec<_> =
                    Decoder::with_ip(64, code, range.start as u64, DecoderOptions::NONE)
                        .into_iter()
                        .filter(|i| i.code() == VEX_Shlx_r32_rm32_r32)
                        .map(|i| i.ip() as u32)
                        .collect();
                if allowed.len() == 1 {
                    unsafe {
                        translate(
                            base + range.start as usize,
                            range.start,
                            code,
                            code,
                            0,
                            &allowed,
                            false,
                            m,
                            &mut stats,
                        )
                    };
                }
                stats.leaf_shifts += stats.register - before;
            }
        }
        if plan.vectors
            && m.fma
            && let Some(code) = leaf_bytes(base, p, bytes, math.clone())
        {
            // SAFETY: approved caller edges and unstarted leaf checked again by the installer.
            stats.fused_calls = unsafe { super::packed::install(base, p, math.start, code, calls) };
        }
    }
    if workers()
        && let Some([math, bits]) = crate::hooks::worker_leaves(&p.original_hash)
    {
        for (range, enabled) in [(math, plan.fused), (bits, plan.integer && m.bmi.bmi2)] {
            if !enabled {
                continue;
            }
            let Some(code) = leaf_bytes(base, p, bytes, range.clone()) else {
                continue;
            };
            let allowed: Vec<_> =
                Decoder::with_ip(64, code, range.start.into(), DecoderOptions::NONE)
                    .into_iter()
                    .filter(|i| {
                        matches!(
                            i.cpuid_features(),
                            [CpuidFeature::FMA | CpuidFeature::BMI2 | CpuidFeature::BMI1]
                        )
                    })
                    .map(|i| i.ip() as u32)
                    .collect();
            // SAFETY: two complete hash-bound, unchanged leaves without
            // unwind entries. Only the bit operation uses an adjacent load.
            unsafe {
                translate(
                    base + range.start as usize,
                    range.start,
                    code,
                    code,
                    0,
                    &allowed,
                    true,
                    m,
                    &mut stats,
                )
            };
        }
    }
    if let Some([add, loop_range]) = vectors {
        let mapped = |r: &std::ops::Range<u32>| {
            let at = p.info.rva_to_file_offset(r.start)? as usize;
            bytes.get(at..at + r.len())
        };
        let start = base + add.start as usize;
        if let Some(code) = mapped(&add)
            && let Some(stub) = super::memory::add_pair(code, start)
        {
            stats.operands.record(start, code, &stub);
        }
        if let Some(code) = mapped(&loop_range) {
            // SAFETY: this hash-bound loop has no interior entries to pairs.
            // translate validates the mapped bytes and branch destinations.
            let region = 0..code.len();
            stats.vector += unsafe {
                vector_native::translate(
                    base + loop_range.start as usize,
                    code,
                    std::slice::from_ref(&region),
                )
            }[1];
        }
    }
    if memory_ops()
        && let Some(leaves) = crate::hooks::memory_leaves(&p.original_hash)
    {
        let additional = crate::hooks::loop_leaves(&p.original_hash).filter(|_| loops());
        let intro_leaves = crate::hooks::intro_leaves(&p.original_hash).filter(|_| intro());
        let previous = leaves.into_iter().chain(additional.into_iter().flatten());
        let current = intro_leaves.into_iter().flatten();
        for (range, new_leaf) in previous
            .map(|r| (r, false))
            .chain(current.map(|r| (r, true)))
        {
            let Some((code, expected)) = verified_leaf(base, p, bytes, range.clone()) else {
                continue;
            };
            // The image walk marks LZCNT before mapping. Require all
            // other bytes to match, apart from verified intro broadcasts.
            let marker = loops()
                && code.len() >= 5
                && code[2..] == expected[2..]
                && expected[..2] == [0x0f, 0x0b]
                && Decoder::new(64, code, DecoderOptions::NONE)
                    .decode()
                    .mnemonic()
                    == Mnemonic::Lzcnt;
            if code != expected && !marker && !(new_leaf && prepared_broadcasts(code, expected)) {
                continue;
            }
            let allowed: Vec<_> =
                Decoder::with_ip(64, code, range.start.into(), DecoderOptions::NONE)
                    .into_iter()
                    .filter(|i| match i.cpuid_features() {
                        [CpuidFeature::FMA] => plan.fused,
                        [CpuidFeature::F16C] => plan.halves,
                        [CpuidFeature::AVX2] => plan.vectors && new_leaf && i.len() >= 5,
                        _ if marker && i.mnemonic() == Mnemonic::Lzcnt => plan.integer,
                        [CpuidFeature::BMI1 | CpuidFeature::BMI2] => plan.integer,
                        _ => false,
                    })
                    .map(|i| i.ip() as u32)
                    .collect();
            // SAFETY: checked complete leaves, no adjacent displacement.
            unsafe {
                translate(
                    base + range.start as usize,
                    range.start,
                    code,
                    expected,
                    0,
                    &allowed,
                    false,
                    m,
                    &mut stats,
                )
            };
        }
    }
    if plan.extended {
        // SAFETY: same verified private mapping. Only disjoint ranges
        // without runtime entries are considered by this pass.
        unsafe { leaves::install(base, p, bytes, functions, plan, m, &mut stats) };
    }
    // SAFETY: only complete, unmodified operations in this image.
    unsafe { stats.finish_fma() };
    // SAFETY: all earlier queues have drained. The main image is still private.
    let (gap_sites, gap_skipped) = unsafe { gaps::install(base, p, bytes, functions, plan, m) };
    #[cfg(test)]
    eprintln!(
        "installed {stats:?} considered={} gap_sites={gap_sites} gap_skipped={gap_skipped}",
        plan.rvas.len()
    );
    tracing::info!(
        gap_sites,
        gap_skipped,
        gap_translation = gaps::enabled(),
        register = stats.register,
        counts = stats.count,
        memory = stats.memory,
        vector = stats.vector,
        skipped = stats.skipped,
        masked = stats.masked,
        leaf_shifts = stats.leaf_shifts,
        fused_calls = stats.fused_calls,
        fused_registers = stats.fused_registers,
        direct_fma_entries = stats.direct_fma_entries,
        masked_reads = stats.masked_reads,
        memory_ops = stats.memory_ops,
        direct_leaves = stats.direct_leaves,
        half_registers = stats.half_registers,
        half_memory = stats.half_memory,
        scene_pairs = stats.scene_pairs,
        unpacks = stats.unpacks,
        play_translation = play(),
        stream_translation = stream(),
        block_translation = blocks(),
        playback_translation = playback(),
        wide_fma = m.fma && plan.fused && super::wide::enabled(),
        block_pairs = stats.block_pairs,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "legacy function translation"
    );
}

impl Stats {
    unsafe fn finish_fma(&mut self) {
        let fma = std::mem::take(&mut self.fma);
        self.direct_fma_entries = fma.entries.direct + self.operands.fused.direct;
        // SAFETY: caller owns every queued location until installation ends.
        let (installed, skipped) = unsafe { fma.install() };
        self.fused_registers = installed;
        self.skipped += skipped;
        // SAFETY: same ownership and lifetime as the register sites.
        let (installed, skipped) = unsafe { std::mem::take(&mut self.operands).install() };
        self.memory_ops = installed;
        self.skipped += skipped;
        // SAFETY: register conversions have disjoint, complete sites.
        let (installed, skipped) = unsafe { std::mem::take(&mut self.halves).install() };
        self.half_registers = installed;
        self.skipped += skipped;
    }
}

fn leaf_bytes<'a>(
    base: usize,
    p: &'a PreparedImage,
    bytes: &[u8],
    r: std::ops::Range<u32>,
) -> Option<&'a [u8]> {
    let (code, expected) = verified_leaf(base, p, bytes, r)?;
    (code == expected).then_some(code)
}

fn verified_leaf<'a, 'b>(
    base: usize,
    p: &'a PreparedImage,
    bytes: &'b [u8],
    r: std::ops::Range<u32>,
) -> Option<(&'a [u8], &'b [u8])> {
    let s = p.info.sections.iter().find(|s| {
        s.characteristics & 0xa200_0020 == 0x2000_0020
            && r.start >= s.rva
            && r.end - s.rva <= s.virtual_size.min(s.file_size)
    })?;
    let off = (s.file_offset as usize) + (r.start - s.rva) as usize;
    let code = p.bytes.get(off..off + r.len())?;
    let expected = bytes.get(off..off + code.len())?;
    if !bmi_native::valid_stream(code) {
        return None;
    }
    let mut live = vec![0; code.len()];
    read_checked((base + r.start as usize) as u64, &mut live)?;
    (live == expected).then_some((code, expected))
}

// Retain the load at the original PC with the same addressing and width.
// When dst aliases count, borrow a register overwritten by the very next
// MOV-immediate. No change to a register or flags precedes the load.
fn load_shift(ins: &Ins, next: &Ins) -> Option<(Vec<u8>, Ins)> {
    if ins.code() != VEX_Shlx_r64_rm64_r64
        || ins.op0_register() == Register::RSP
        || ins.op2_register() == Register::RSP
        || ins.op1_kind() != OpKind::Memory
        || ins.memory_base() != Register::R12
        || ins.memory_index() != Register::None
        || ins.memory_displacement64() != 0
        || ins.has_segment_prefix()
        || !matches!(
            next.code(),
            Mov_r32_imm32
                | Mov_rm64_r64
                | Mov_r64_rm64
                | Add_rm32_r32
                | Add_r32_rm32
                | Or_rm64_r64
                | Or_r64_rm64
        )
        || !(0..next.op_count()).all(|i| match next.op_kind(i) {
            OpKind::Register => next.op_register(i).full_register() != Register::RSP,
            OpKind::Immediate32 => true,
            _ => false,
        })
    {
        return None;
    }
    let mut dst = ins.op0_register();
    if dst == ins.op2_register() {
        if next.code() != Mov_r32_imm32 {
            return None;
        }
        dst = next.op0_register().full_register();
        if dst == ins.op2_register() {
            return None;
        }
    }
    let mut load = *ins;
    load.set_code(Mov_r64_rm64);
    load.set_op0_register(dst);
    let mut encoder = Encoder::new(64);
    encoder.encode(&load, ins.ip()).ok()?;
    let prefix = encoder.take_buffer();
    let check = Decoder::with_ip(64, &prefix, ins.ip(), DecoderOptions::NONE).decode();
    if check.code() != Mov_r64_rm64
        || check.op0_register() != dst
        || check.memory_base() != Register::R12
        || check.memory_index() != Register::None
        || check.memory_displacement64() != 0
        || check.memory_size() != ins.memory_size()
        || check.has_segment_prefix()
    {
        return None;
    }
    let mut shift = *ins;
    shift.set_op1_kind(OpKind::Register);
    shift.set_op1_register(dst);
    Some((prefix, shift))
}

// One bit-field update. Invert the mask at the end of the register
// operation. The following AND still reads the original qword at the
// original PC and produces the same defined flags as ANDN.
fn shift_mask(shift: &Ins, mask: &Ins, m: Missing) -> Option<(Vec<u8>, Vec<u8>)> {
    use Register::{R9, RCX, RDX};
    if shift.code() != VEX_Shlx_r64_rm64_r64
        || shift.len() != 5
        || shift.op0_register() != RDX
        || shift.op1_register() != RDX
        || mask.code() != VEX_Andn_r64_r64_rm64
        || mask.op0_register() != RDX
        || mask.op1_register() != RDX
        || mask.op2_kind() != OpKind::Memory
        || mask.has_segment_prefix()
        || mask.memory_base() != RCX
        || mask.memory_index() != R9
        || mask.memory_index_scale() != 8
        || mask.memory_displacement64() != 0
    {
        return None;
    }
    let mut stub = integer::lower(shift, m)?;
    stub.extend([0x48, 0xf7, 0xd2, 0xc3]); // not rdx, ret
    let mut load = *mask;
    load.set_code(And_r64_rm64);
    load.set_op1_kind(OpKind::Memory);
    let mut enc = Encoder::new(64);
    enc.encode(&load, mask.ip()).ok()?;
    let out = enc.take_buffer();
    let check = Decoder::new(64, &out, DecoderOptions::NONE).decode();
    (check.code() == And_r64_rm64
        && check.op0_register() == RDX
        && check.memory_size() == mask.memory_size()
        && check.memory_base() == RCX
        && check.memory_index() == R9
        && check.memory_index_scale() == 8
        && check.memory_displacement64() == 0
        && out.len() <= mask.len())
    .then_some((stub, out))
}

// These two indexed stack reads follow 32-bit writes to the index.
// The high half is zero even for a negative signed input, so the read
// cannot alias the new return address or the stub's saved registers.
// The original instruction still supplies the displacement and scale.
fn play_index(ops: &[Ins], idx: usize, ip: u32) -> bool {
    let Some(n) = idx.checked_sub(3) else {
        return false;
    };
    let [shift, a, b, read] = &ops[n..=idx] else {
        return false;
    };
    if !play()
        || read.memory_base() != Register::RSP
        || ops.iter().any(|op| {
            op.op0_kind() == OpKind::NearBranch64
                && (a.ip()..read.next_ip()).contains(&op.near_branch_target())
        })
    {
        return false;
    }
    match (ip, read.code()) {
        // SAR on EDI always clears the high half, even when the low
        // dword is negative. The scaled offset cannot alias our saves.
        (0x52d0998, VEX_Shrx_r64_rm64_r64) if stream() => {
            b.code() == Sar_rm32_1
                && b.op0_register() == Register::EDI
                && read.memory_index() == Register::RDI
                && read.memory_index_scale() == 8
                && read.memory_displacement64() == 48
        }
        (0x52d09db, VEX_Bzhi_r32_rm32_r32) => {
            shift.code() == Sar_rm32_1
                && shift.op0_register() == Register::EAX
                && a.code() == And_rm8_imm8
                && a.op0_register() == Register::CL
                && b.code() == Lea_r32_m
                && b.op0_register() == Register::EDX
                && read.memory_index() == Register::RAX
                && read.memory_index_scale() == 8
                && read.memory_displacement64() == 48
        }
        (0x2e6b8e8, VEX_Vfmadd213ss_xmm_xmm_xmmm32) => {
            shift.code() == Shl_rm32_imm8
                && shift.op0_register() == Register::ECX
                && shift.immediate8() == 2
                && [a, b]
                    .iter()
                    .all(|op| op.code() == VEX_Vfmadd231ss_xmm_xmm_xmmm32)
                && read.memory_index() == Register::RCX
                && read.memory_index_scale() == 1
                && read.memory_displacement64() == 96
        }
        _ => false,
    }
}

// The audio mixer bounds its unsigned channel index before using a
// six-element stack array. Reject any other indexed stack addressing,
// including an entry that could bypass the comparison.
fn bounded_mix(ops: &[Ins], idx: usize) -> bool {
    let Some(n) = idx.checked_sub(4) else {
        return false;
    };
    let [cmp, skip, a, b, fma] = &ops[n..=idx] else {
        return false;
    };
    cmp.code() == Cmp_rm64_imm8
        && cmp.op0_register() == Register::RCX
        && cmp.immediate8() == 5
        && skip.code() == Ja_rel8_64
        && skip.near_branch_target() >= fma.next_ip()
        && a.code() == VEX_Vmovss_xmm_m32
        && b.code() == VEX_Vmovss_xmm_m32
        && fma.mnemonic() == Mnemonic::Vfmadd213ss
        && fma.memory_index() == Register::RCX
        && fma.memory_index_scale() == 4
        && fma.memory_displacement64() == 32
        && !ops.iter().any(|op| {
            op.op0_kind() == OpKind::NearBranch64
                && (skip.ip()..fma.next_ip()).contains(&op.near_branch_target())
        })
}

// One packed mixer loop increments RDX from zero. The only other
// entry to the load is its own back edge. Keep its positive offsets
// relative to the original RSP, above the stub's temporary storage.
fn stream_mix(ops: &[Ins], idx: usize, ip: u32) -> bool {
    if !stream() || ip != 0x4ed4320 || idx < 2 {
        return false;
    }
    let Some([zero, load, fma, store, step, cmp, back]) = ops.get(idx - 2..idx + 5) else {
        return false;
    };
    zero.code() == Xor_rm32_r32
        && zero.op0_register() == Register::EDX
        && zero.op1_register() == Register::EDX
        && load.code() == VEX_Vmovaps_xmm_xmmm128
        && load.memory_displacement64() == 0x3ef0
        && fma.code() == VEX_Vfnmadd213ps_xmm_xmm_xmmm128
        && fma.memory_displacement64() == 0x70
        && store.code() == VEX_Vmovaps_xmmm128_xmm
        && store.memory_displacement64() == 0x70
        && [load, fma, store].iter().all(|i| {
            i.memory_base() == Register::RSP
                && i.memory_index() == Register::RDX
                && i.memory_index_scale() == 1
        })
        && step.code() == Add_rm64_imm8
        && step.op0_register() == Register::RDX
        && step.immediate8() == 16
        && cmp.code() == Cmp_rm64_r64
        && cmp.op0_register() == Register::RAX
        && cmp.op1_register() == Register::RDX
        && back.code() == Jne_rel8_64
        && back.near_branch_target() == load.ip()
        && !ops.iter().any(|op| {
            op.op0_kind() == OpKind::NearBranch64
                && op.ip() != back.ip()
                && (load.ip()..back.next_ip()).contains(&op.near_branch_target())
        })
}

fn intro_tail(first: &Ins, next: &Ins) -> bool {
    match (first.code(), next.code()) {
        (VEX_Vpcmpeqd_ymm_ymm_ymmm256, Lea_r64_m) if simd() => {
            next.op0_register() == Register::RDX
                && next.memory_base() == Register::R15
                && next.memory_index() == Register::None
                && next.memory_displacement64() == u64::MAX
        }
        (VEX_Vpcmpgtd_ymm_ymm_ymmm256, Add_rm64_imm8) => {
            next.op0_kind() == OpKind::Register
                && next.op0_register() == Register::R10
                && next.immediate8() == 32
        }
        (VEX_Vpaddd_ymm_ymm_ymmm256, Popcnt_r32_rm32) => {
            next.op1_kind() == OpKind::Register
                && next.op1_register() == Register::EDI
                && next.op0_register() == Register::EAX
                && std::is_x86_feature_detected!("popcnt")
        }
        (VEX_Vpcmpeqd_ymm_ymm_ymmm256, Lea_r32_m) => {
            next.op0_register() == Register::EAX
                && next.memory_base() == Register::RCX
                && next.memory_index() == Register::None
                && next.memory_displacement64() == 7
        }
        _ => false,
    }
}

// SAFETY: as for install. The verified paired functions additionally
// have no indirect or external entries into the displaced instructions.
#[allow(clippy::too_many_arguments)]
unsafe fn translate(
    address: usize,
    rva: u32,
    code: &[u8],
    expected: &[u8],
    prologue: usize,
    allowed: &[u32],
    pair: bool,
    m: Missing,
    stats: &mut Stats,
) {
    if code.len() != expected.len() || !bmi_native::valid_stream(code) {
        return;
    }
    let insns: Vec<_> = Decoder::new(64, code, DecoderOptions::NONE)
        .into_iter()
        .collect();
    // The Windows ABI has no red zone. Decline any routine that addresses
    // storage below the current stack pointer explicitly.
    if insns.iter().any(|i| {
        i.memory_base() == Register::RSP
            && (i.memory_displacement64() as i64) < 0
            && i.mnemonic() != Mnemonic::Lea
            && !(blocks() && block_pairs::bounded_stack(rva, i))
    }) {
        return;
    }
    let pair_short = blocks()
        && !insns
            .iter()
            .any(|i| i.flow_control() == iced_x86::FlowControl::IndirectBranch);
    let mut through = prologue;
    for (idx, ins) in insns.iter().enumerate() {
        let start = ins.ip() as usize;
        if start < through || allowed.binary_search(&(rva + start as u32)).is_err() {
            continue;
        }
        let mut end = ins.next_ip() as usize;
        let count = matches!(ins.mnemonic(), Mnemonic::Tzcnt | Mnemonic::Lzcnt);
        if count {
            if expected.get(start..start + 2) != Some(&[0x0f, 0x0b])
                || code[start + 2..end] != expected[start + 2..end]
            {
                continue;
            }
        } else if code[start..end] != expected[start..end] {
            continue;
        }
        if scene() {
            if let Some(new) = vector_native::unpack(ins, &code[start..end]) {
                // SAFETY: identical operands and length, re-decoded at the original PC.
                if unsafe { crate::patch(address + start, &code[start..end], &new) }.is_ok() {
                    stats.unpacks += 1;
                } else {
                    stats.skipped += 1;
                }
                continue;
            }
            if let Some((r, stub)) = scene_pairs::lower(
                address, rva, &insns, idx, code, expected, through, allowed, m,
            ) {
                through = r.end;
                stats
                    .operands
                    .record(address + r.start, &expected[r], &stub);
                stats.scene_pairs += 1;
                continue;
            }
        }
        if ins.len() == 4
            && operands()
            && let Some((r, stub)) =
                operand_pairs::lower(rva + start as u32, &insns, idx, code, expected, through, m)
        {
            through = r.end;
            stats
                .operands
                .record(address + r.start, &expected[r], &stub);
            continue;
        }
        if ins.len() == 4
            && blocks()
            && let Some((from, stub)) =
                block_pairs::leading(address, rva, &insns, idx, code, expected, through, m)
        {
            stats
                .operands
                .record(address + from, &expected[from..end], &stub);
            stats.block_pairs += 1;
            through = end;
            continue;
        }
        // Preserve the established direct count stubs in audited paired functions.
        if pair_short
            && !(pair && count)
            && ins.len() == 4
            && let Some((limit, stub)) =
                block_pairs::lower(address, rva, &insns, idx, code, expected, allowed, m)
        {
            through = limit;
            stats
                .operands
                .record(address + start, &expected[start..limit], &stub);
            stats.block_pairs += 1;
            continue;
        }
        if m.movbe
            && ins.mnemonic() == Mnemonic::Movbe
            && simd()
            && let Some(new) = super::memory::swapped_load(ins)
        {
            // SAFETY: equal length, identical read and verified original bytes.
            if unsafe { crate::patch(address + start, &code[start..end], &new) }.is_ok() {
                stats.memory += 1;
            } else {
                stats.skipped += 1;
            }
            continue;
        }
        if ins.memory_base() == Register::RSP
            && ins.memory_index() != Register::None
            && match ins.mnemonic() {
                Mnemonic::Vfnmadd213ps => !stream_mix(&insns, idx, rva + start as u32),
                Mnemonic::Shrx | Mnemonic::Bzhi | Mnemonic::Vfmadd213ss => {
                    !bounded_mix(&insns, idx) && !play_index(&insns, idx, rva + start as u32)
                }
                _ => false,
            }
        {
            continue;
        }
        if memory_ops()
            && stats
                .operands
                .record_operand(ins, address + start, m, &expected[start..end])
        {
            continue;
        }
        if ins.cpuid_features() == [CpuidFeature::F16C] {
            if m.f16c
                && operands()
                && let Some(stub) = super::memory::half_operand(ins, address + start)
            {
                stats
                    .operands
                    .record(address + start, &code[start..end], &stub);
                stats.half_memory += 1;
            } else if m.f16c
                && simd()
                && let Some(op) = super::half::describe(ins)
            {
                let mut stub = Vec::new();
                super::fma_native::entry(&mut stub, op);
                stats
                    .halves
                    .record(address + start, &code[start..end], &stub);
            }
            continue;
        }
        if ins.cpuid_features() == [CpuidFeature::FMA] {
            if m.fma && workers() {
                stats.fma.record(address + start, &code[start..end], ins);
            }
            continue;
        }
        let vector = ins.cpuid_features() == [CpuidFeature::AVX2];
        if vector {
            if workers()
                && let Some(new) = vector_native::masked_read(ins, &code[start..end])
            {
                // SAFETY: verified same-PC masked read, including disabled lanes.
                if unsafe { crate::patch(address + start, &code[start..end], &new) }.is_ok() {
                    stats.masked_reads += 1;
                } else {
                    stats.skipped += 1;
                }
                continue;
            }
            if loading() {
                if let Some(new) = vector_native::masked_store(ins, &code[start..end]) {
                    // SAFETY: original and new masked stores have the same
                    // address, length, lane width and fault location.
                    if unsafe { crate::patch(address + start, &code[start..end], &new) }.is_ok() {
                        stats.masked += 1;
                    } else {
                        stats.skipped += 1;
                    }
                    continue;
                }
            } else if matches!(
                ins.mnemonic(),
                Mnemonic::Vpaddd
                    | Mnemonic::Vpsubd
                    | Mnemonic::Vpcmpeqd
                    | Mnemonic::Vpshufb
                    | Mnemonic::Vpsrlq
                    | Mnemonic::Vpbroadcastb
            ) {
                continue;
            }
        }
        if workers()
            && pair
            && m.bmi.bmi1
            && m.bmi.bmi2
            && let Some(next) = insns.get(idx + 1)
            && let Some((stub, load)) = shift_mask(ins, next, m)
            && allowed.binary_search(&(rva + next.ip() as u32)).is_ok()
            && !insns.iter().any(|i| {
                i.op0_kind() == OpKind::NearBranch64 && i.near_branch_target() == next.ip()
            })
        {
            let last = next.next_ip() as usize;
            if code[start..last] == expected[start..last] {
                // SAFETY: only the verified leaf has this pair. Keep the
                // read at the same address with the same addressing mode.
                if unsafe {
                    crate::detour::call_stub_with_tail(
                        address + start,
                        &code[start..last],
                        &stub,
                        &load,
                    )
                }
                .is_ok()
                {
                    stats.register += 1;
                    stats.memory += 1;
                    through = last;
                } else {
                    stats.skipped += 1;
                }
                continue;
            }
        }
        let mut prefix = Vec::new();
        let mut op = *ins;
        let mut tail = Vec::new();
        let mut extracted = false;
        let ip = rva + start as u32;
        let extra = simd() && crate::hooks::simd_pair(ip);
        let loop_pair = extra || (loops() && crate::hooks::loading_loop_pair(ip));
        let intro_pair = extra || (intro() && (pair || crate::hooks::intro_pair(ip)));
        let pack = loop_pair
            && ins.code() == VEX_Vpcmpgtq_ymm_ymm_ymmm256
            && insns
                .get(idx + 1)
                .is_some_and(|n| n.code() == VEX_Vpackssdw_ymm_ymm_ymmm256);
        if ins.len() < 5 || ins.op1_kind() == OpKind::Memory || pack {
            if !pair && !loop_pair && !intro_pair {
                continue;
            }
            let Some(next) = insns.get(idx + 1) else {
                continue;
            };
            if insns.iter().any(|i| {
                i.op0_kind() == OpKind::NearBranch64 && i.near_branch_target() == next.ip()
            }) {
                continue;
            }
            if count {
                let sub = matches!(next.code(), Sub_rm32_r32 | Sub_r32_rm32)
                    && (0..2).all(|i| {
                        next.op_kind(i) == OpKind::Register && next.op_register(i) != Register::ESP
                    });
                let flip = loading()
                    && ins.mnemonic() == Mnemonic::Lzcnt
                    && ins.op0_register() == Register::EAX
                    && next.code() == Xor_AL_imm8
                    && next.immediate8() == 31;
                let shift = loop_pair
                    && ins.mnemonic() == Mnemonic::Tzcnt
                    && next.code() == Shl_rm32_imm8
                    && next.op0_kind() == OpKind::Register
                    && next.op0_register() == Register::EAX
                    && next.immediate8() == 4;
                if !sub && !flip && !shift {
                    continue;
                }
            } else if vector && loading() {
                if workers()
                    && ins.code() == VEX_Vpackssdw_ymm_ymm_ymmm256
                    && next.code() == VEX_Vextracti128_xmmm128_ymm_imm8
                    && next.op0_kind() == OpKind::Register
                {
                    // The image walk already replaced the lane extract.
                    // Only copy its checked AVX1 register form.
                    let last = next.next_ip() as usize;
                    let Some(avx) = super::native::replacement(next, &code[end..last]) else {
                        continue;
                    };
                    if expected[end..last] != avx[..next.len()] {
                        continue;
                    }
                    tail.extend_from_slice(&expected[end..last]);
                    extracted = true;
                } else if (pack
                    || (intro_pair
                        && ins.code() == VEX_Vpunpckhwd_ymm_ymm_ymmm256
                        && next.code() == VEX_Vpunpcklwd_ymm_ymm_ymmm256)
                    || (intro_pair
                        && simd()
                        && matches!(
                            (ins.code(), next.code()),
                            (VEX_Vpsubd_ymm_ymm_ymmm256, VEX_Vpsllw_ymm_ymm_imm8)
                                | (VEX_Vpaddb_ymm_ymm_ymmm256, VEX_Vpaddb_ymm_ymm_ymmm256)
                        ))
                    || (ins.code() == VEX_Vpaddd_ymm_ymm_ymmm256 && next.code() == ins.code())
                    || (workers()
                        && matches!(
                            (ins.code(), next.code()),
                            (VEX_Vpsubq_ymm_ymm_ymmm256, VEX_Vpaddq_ymm_ymm_ymmm256)
                                | (VEX_Vpaddq_ymm_ymm_ymmm256, VEX_Vpcmpgtq_ymm_ymm_ymmm256)
                        )))
                    && allowed.binary_search(&(rva + next.ip() as u32)).is_ok()
                {
                    let Some(second) = vector_native::register_op(next) else {
                        continue;
                    };
                    tail = second;
                } else if intro_pair && intro_tail(ins, next) {
                    // Plain register arithmetic, executed after restoring
                    // the original flags, scratch registers and stack.
                    tail.extend_from_slice(&code[end..next.next_ip() as usize]);
                } else if !(ins.code() == VEX_Vpaddq_ymm_ymm_ymmm256
                    && next.code() == Add_rm64_imm8
                    && next.op0_kind() == OpKind::Register
                    && next.op0_register() != Register::RSP)
                {
                    continue;
                }
            } else {
                let Some((load, shift)) = load_shift(ins, next) else {
                    continue;
                };
                prefix = load;
                op = shift;
            }
            let last = next.next_ip() as usize;
            if (!extracted && code[end..last] != expected[end..last])
                || last - start < 5 + prefix.len()
            {
                continue;
            }
            if tail.is_empty() {
                tail.extend_from_slice(&code[end..last]);
            }
            end = last;
        }
        let Some(mut stub) = (if vector {
            vector_native::register_op(&op)
        } else {
            integer::lower(&op, m)
        }) else {
            continue;
        };
        stub.extend_from_slice(&tail);
        stub.push(0xc3);
        // Byte blends and independent dword shifts can exceed the direct call's
        // three slots. Use the same variable-size code buffer as memory
        // operands, retaining the exact original bytes for installation.
        if play()
            && matches!(
                ins.code(),
                VEX_Vpsllvd_ymm_ymm_ymmm256
                    | VEX_Vpsrlvd_ymm_ymm_ymmm256
                    | VEX_Vpblendvb_ymm_ymm_ymmm256_ymm
            )
            && prefix.is_empty()
            && ins.op2_kind() == OpKind::Register
        {
            stats
                .operands
                .record(address + start, &expected[start..end], &stub);
            through = end;
            continue;
        }
        // SAFETY: all bytes compared against the immutable mapping above.
        // The bounded stub restores stack and scratch registers before RET.
        if unsafe {
            crate::detour::call_legacy_stub(address + start, &expected[start..end], &prefix, &stub)
        }
        .is_err()
        {
            stats.skipped += 1;
            continue;
        }
        through = end;
        if count {
            stats.count += 1;
        } else if vector {
            stats.vector += 1;
        } else if !prefix.is_empty() {
            stats.memory += 1;
        } else {
            stats.register += 1;
        }
    }
}

#[cfg(test)]
#[path = "function_tests.rs"]
pub(super) mod tests;
