//! AVX2 integer operations split at 128-bit lane boundaries. Cross-lane
//! operations use explicit indexes. Values in V are in Intel byte order.
use super::*;
use std::arch::x86_64::*;
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT_XSTATE_AMD64, GetXStateFeaturesMask, LocateXStateFeature, M128A, SetXStateFeaturesMask,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct V(pub(super) [u8; 32]);
macro_rules! element {
    ($get:ident,$put:ident,$ty:ty,$n:literal) => {
        pub(super) fn $get(self, i: usize) -> $ty {
            <$ty>::from_le_bytes(self.0[i * $n..(i + 1) * $n].try_into().unwrap())
        }
        pub(super) fn $put(&mut self, i: usize, value: $ty) {
            self.0[i * $n..(i + 1) * $n].copy_from_slice(&value.to_le_bytes());
        }
    };
}
impl V {
    element!(w, put_w, u16, 2);
    element!(d, put_d, u32, 4);
    element!(q, put_q, u64, 8);
    fn copy(&mut self, i: usize, v: V, j: usize, n: usize) {
        self.0[i * n..(i + 1) * n].copy_from_slice(&v.0[j * n..(j + 1) * n])
    }
}
fn index(r: Register) -> Option<usize> {
    ((r.is_xmm() || r.is_ymm()) && r.number() < 16).then(|| r.number())
}

// Only call for a genuine OS exception context. Never assume that the
// extended-state area is adjacent to the fixed-size CONTEXT.
struct Bank {
    upper: *mut M128A,
    mask: u64,
}
impl Bank {
    unsafe fn open(ctx: &mut CONTEXT) -> Option<Self> {
        if ctx.ContextFlags & CONTEXT_XSTATE_AMD64 != CONTEXT_XSTATE_AMD64 {
            return None;
        }
        let mut len = 0;
        let mut mask = 0;
        // SAFETY: extended context guaranteed by caller and checked above.
        let upper = unsafe { LocateXStateFeature(ctx, 2, &mut len) }.cast::<M128A>();
        if upper.is_null() || len < 256 || unsafe { GetXStateFeaturesMask(ctx, &mut mask) } == 0 {
            return None;
        }
        Some(Self { upper, mask })
    }
    fn get(&self, ctx: &CONTEXT, r: Register) -> Option<V> {
        let i = index(r)?;
        let mut v = V::default();
        // SAFETY: the OS XMM bank contains 16 slots. A missing AVX
        // component in the save mask means an all-zero upper bank.
        let lo = unsafe { ctx.Anonymous.FltSave.XmmRegisters[i] };
        v.put_q(0, lo.Low);
        v.put_q(1, lo.High as u64);
        if r.is_ymm() && self.mask & 4 != 0 {
            let hi = unsafe { self.upper.add(i).read_unaligned() };
            v.put_q(2, hi.Low);
            v.put_q(3, hi.High as u64);
        }
        Some(v)
    }
    fn put(&mut self, ctx: &mut CONTEXT, r: Register, mut v: V) -> Option<()> {
        let i = index(r)?;
        if r.is_xmm() {
            v.0[16..].fill(0)
        }
        // SAFETY: open checked both the OS context and the upper area size.
        // On first use initialize all other upper registers to architectural
        // zero. Never restore uninitialized bytes by setting the mask.
        unsafe {
            if self.mask & 4 == 0 {
                if SetXStateFeaturesMask(ctx, self.mask | 4) == 0 {
                    return None;
                }
                self.upper.cast::<u8>().write_bytes(0, 256);
                self.mask |= 4;
            }
            ctx.Anonymous.FltSave.XmmRegisters[i] = M128A {
                Low: v.q(0),
                High: v.q(1) as i64,
            };
            self.upper.add(i).write_unaligned(M128A {
                Low: v.q(2),
                High: v.q(3) as i64,
            });
        }
        Some(())
    }
}

fn masked(bank: &mut Bank, c: &mut CONTEXT, ins: &Instruction) -> Option<()> {
    let size = if ins.mnemonic() == Mnemonic::Vpmaskmovd {
        4
    } else {
        8
    };
    let width = ins.op1_register().size();
    let mask = bank.get(c, ins.op1_register())?;
    let write = ins.op0_kind() == OpKind::Memory;
    let at = address(c, ins, if write { 0 } else { 2 })?;
    let mut data = if write {
        bank.get(c, ins.op2_register())?
    } else {
        V::default()
    };
    // Only selected lanes are memory accesses. Validate all of them before
    // issuing a store, even for a mask spanning multiple pages.
    for i in (0..width).step_by(size) {
        if mask.0[i + size - 1] & 128 != 0 && !accessible(at.wrapping_add(i as u64), size, write) {
            return None;
        }
    }
    for i in (0..width).step_by(size) {
        if mask.0[i + size - 1] & 128 == 0 {
            continue;
        }
        let ptr = at.wrapping_add(i as u64);
        if write {
            store(ptr, &data.0[i..i + size])?
        } else {
            read(ptr, &mut data.0[i..i + size])?
        }
    }
    if !write {
        bank.put(c, ins.op0_register(), data)?
    }
    Some(())
}

fn gather(bank: &mut Bank, c: &mut CONTEXT, ins: &Instruction) -> Option<()> {
    use Mnemonic::*;
    let n = match ins.mnemonic() {
        Vpgatherdd | Vpgatherqd | Vgatherdps | Vgatherqps => 4,
        Vpgatherdq | Vpgatherqq | Vgatherdpd | Vgatherqpd => 8,
        _ => return None,
    };
    let d = ins.op0_register();
    let m = ins.op2_register();
    let r = ins.memory_index();
    if index(d)? == index(m)? || index(d)? == index(r)? || index(m)? == index(r)? {
        return None;
    }
    let idx = bank.get(c, r)?;
    let mask = bank.get(c, m)?;
    let mut out = bank.get(c, d)?;
    let lanes = (d.size() / n).min(r.size() / if ins.vsib()? { 8 } else { 4 });
    for i in 0..lanes {
        if mask.0[(i + 1) * n - 1] & 128 == 0 {
            continue;
        }
        let at = ins.virtual_address(1, i, |reg, lane, size| match reg {
            Register::DS | Register::ES | Register::SS | Register::CS => Some(0),
            x if x == r => Some(if size == 4 {
                idx.d(lane) as i32 as i64 as u64
            } else {
                idx.q(lane)
            }),
            _ => Some(*gpr(c, bmi::reg(reg)?)?),
        })?;
        read(at, &mut out.0[i * n..(i + 1) * n])?;
    }
    out.0[lanes * n..].fill(0);
    bank.put(c, d, out)?;
    bank.put(c, m, V::default())
}

pub(super) unsafe fn execute(c: &mut CONTEXT, ins: &Instruction) -> Option<()> {
    use Mnemonic::*;
    // SAFETY: the caller passes the original exception context.
    let mut bank = unsafe { Bank::open(c) }?;
    let op = ins.mnemonic();
    if matches!(op, Vpmaskmovd | Vpmaskmovq) {
        return masked(&mut bank, c, ins);
    }
    if ins.vsib().is_some() {
        return gather(&mut bank, c, ins);
    }
    if op == Vmovntdqa && address(c, ins, 1)? & 31 != 0 {
        return None;
    }
    let mut input = [V::default(); 4];
    let mut out_addr = None;
    let n = ins.memory_size().size();
    for i in 0..ins.op_count() {
        let v = &mut input[i as usize];
        match ins.op_kind(i) {
            OpKind::Register if i == 0 && op == Vpmovmskb => (),
            OpKind::Register => *v = bank.get(c, ins.op_register(i))?,
            OpKind::Memory if i == 0 => out_addr = Some(address(c, ins, 0)?),
            OpKind::Memory => read(address(c, ins, i)?, v.0.get_mut(..n)?)?,
            OpKind::Immediate8 => v.0[0] = ins.immediate8(),
            _ => return None,
        }
    }
    if op == Vpmovmskb {
        let mut bits = 0u64;
        for (i, &byte) in input[1].0.iter().enumerate() {
            bits |= u64::from(byte >> 7) << i;
        }
        *reg(c, ins.op0_register())? = bits;
        return Some(());
    }
    let mut status = c.MxCsr & !63;
    // SAFETY: only selected on hosts supporting SSE4.2.
    let value = unsafe { evaluate(ins, input, &mut status) }?;
    if status & (!(status >> 7)) & 63 != 0 {
        return None;
    }
    if let Some(at) = out_addr {
        if !matches!(op, Vcvtps2ph | Vextracti128) {
            return None;
        }
        store(at, value.0.get(..n)?)?;
    } else {
        bank.put(c, ins.op0_register(), value)?;
    }
    status |= c.MxCsr & 63;
    c.MxCsr = status;
    c.Anonymous.FltSave.MxCsr = status;
    Some(())
}

#[target_feature(enable = "sse4.2")]
pub(super) fn evaluate(ins: &Instruction, [dst, a, b, m]: [V; 4], status: &mut u32) -> Option<V> {
    use Mnemonic::*;
    let op = ins.mnemonic();
    let width = ins.op0_register().size();
    let imm = ins.immediate8() as usize;
    let mut out = V::default();
    match op {
        Vcvtph2ps => {
            for i in 0..width / 4 {
                out.put_d(i, fp::expand(a.w(i), status))
            }
        }
        Vcvtps2ph => {
            let mode = if imm & 4 != 0 {
                (*status >> 13) & 3
            } else {
                (imm & 3) as u32
            };
            for i in 0..ins.op1_register().size() / 4 {
                out.put_w(i, fp::narrow(a.d(i), mode, status))
            }
        }
        Vextracti128 => out.copy(0, a, imm & 1, 16),
        Vinserti128 => {
            out = a;
            out.copy(imm & 1, b, 0, 16);
        }
        Vperm2i128 => {
            for i in 0..2 {
                let k = imm >> (4 * i);
                if k & 8 == 0 {
                    out.copy(i, if k & 2 == 0 { a } else { b }, k & 1, 16)
                }
            }
        }
        Vpermd | Vpermps => {
            for i in 0..8 {
                out.copy(i, b, a.d(i) as usize & 7, 4)
            }
        }
        Vpermq | Vpermpd => {
            for i in 0..4 {
                out.copy(i, a, imm >> (2 * i) & 3, 8)
            }
        }
        Vpbroadcastb | Vpbroadcastw | Vpbroadcastd | Vpbroadcastq | Vbroadcastss | Vbroadcastsd
        | Vbroadcasti128 => {
            let n = match op {
                Vpbroadcastb => 1,
                Vpbroadcastw => 2,
                Vpbroadcastd | Vbroadcastss => 4,
                Vbroadcasti128 => 16,
                _ => 8,
            };
            for i in 0..width / n {
                out.copy(i, a, 0, n)
            }
        }
        Vmovntdqa => out = a,
        Vmpsadbw => {
            for part in 0..2 {
                let field = imm >> (3 * part);
                let x = 16 * part + (field & 4);
                let y = 16 * part + (field & 3) * 4;
                for k in 0..8 {
                    let sum = (0..4)
                        .map(|j| u16::from(a.0[x + k + j].abs_diff(b.0[y + j])))
                        .sum();
                    out.put_w(8 * part + k, sum)
                }
            }
        }
        Vpsllvd | Vpsrlvd | Vpsravd => {
            for i in 0..width / 4 {
                let n = b.d(i);
                out.put_d(
                    i,
                    match op {
                        Vpsllvd => a.d(i).checked_shl(n).unwrap_or(0),
                        Vpsrlvd => a.d(i).checked_shr(n).unwrap_or(0),
                        _ => ((a.d(i) as i32) >> n.min(31)) as u32,
                    },
                )
            }
        }
        Vpsllvq | Vpsrlvq => {
            for i in 0..width / 8 {
                let n = b.q(i).min(64) as u32;
                out.put_q(
                    i,
                    if op == Vpsllvq {
                        a.q(i).checked_shl(n)
                    } else {
                        a.q(i).checked_shr(n)
                    }
                    .unwrap_or(0),
                )
            }
        }
        Vpblendd | Vpblendw | Vpblendvb => {
            let n = match op {
                Vpblendd => 4,
                Vpblendw => 2,
                _ => 1,
            };
            for i in 0..width / n {
                let use_b = if n == 1 {
                    m.0[i] & 128 != 0
                } else {
                    imm & (1 << (i % 8)) != 0
                };
                out.copy(i, if use_b { b } else { a }, i, n)
            }
        }
        Vpshufd | Vpshuflw | Vpshufhw => {
            for lane in [0, 16] {
                out.0[lane..lane + 16].copy_from_slice(&a.0[lane..lane + 16]);
                let n = if op == Vpshufd { 4 } else { 2 };
                let base = lane / n + if op == Vpshufhw { 4 } else { 0 };
                for i in 0..4 {
                    out.copy(base + i, a, base + ((imm >> (2 * i)) & 3), n)
                }
            }
        }
        Vpslldq | Vpsrldq | Vpalignr => {
            for lane in [0, 16] {
                for i in 0usize..16 {
                    let j = if op == Vpslldq {
                        i.wrapping_sub(imm)
                    } else {
                        i + imm
                    };
                    out.0[lane + i] = if j < 16 {
                        if op == Vpalignr {
                            b.0[lane + j]
                        } else {
                            a.0[lane + j]
                        }
                    } else if op == Vpalignr && j < 32 {
                        a.0[lane + j - 16]
                    } else {
                        0
                    };
                }
            }
        }
        _ if ins.cpuid_features() == [CpuidFeature::FMA] => {
            return fp::fused(ins, dst, a, b, status);
        }
        _ => {
            for lane in [0, 16] {
                // SAFETY: the lane is always a complete unaligned 16-byte span.
                let load =
                    |v: &V, at: usize| unsafe { _mm_loadu_si128(v.0.as_ptr().add(at).cast()) };
                let x = load(&a, lane);
                let y = load(&b, lane);
                let count = load(&b, 0);
                let z = match op {
                    Vpaddb => _mm_add_epi8(x, y),
                    Vpaddw => _mm_add_epi16(x, y),
                    Vpaddd => _mm_add_epi32(x, y),
                    Vpaddq => _mm_add_epi64(x, y),
                    Vpsubb => _mm_sub_epi8(x, y),
                    Vpsubw => _mm_sub_epi16(x, y),
                    Vpsubd => _mm_sub_epi32(x, y),
                    Vpsubq => _mm_sub_epi64(x, y),
                    Vpcmpeqb => _mm_cmpeq_epi8(x, y),
                    Vpcmpeqw => _mm_cmpeq_epi16(x, y),
                    Vpcmpeqd => _mm_cmpeq_epi32(x, y),
                    Vpcmpeqq => _mm_cmpeq_epi64(x, y),
                    Vpcmpgtb => _mm_cmpgt_epi8(x, y),
                    Vpcmpgtw => _mm_cmpgt_epi16(x, y),
                    Vpcmpgtd => _mm_cmpgt_epi32(x, y),
                    Vpcmpgtq => _mm_cmpgt_epi64(x, y),
                    Vpunpcklbw => _mm_unpacklo_epi8(x, y),
                    Vpunpcklwd => _mm_unpacklo_epi16(x, y),
                    Vpunpckldq => _mm_unpacklo_epi32(x, y),
                    Vpunpcklqdq => _mm_unpacklo_epi64(x, y),
                    Vpunpckhbw => _mm_unpackhi_epi8(x, y),
                    Vpunpckhwd => _mm_unpackhi_epi16(x, y),
                    Vpunpckhdq => _mm_unpackhi_epi32(x, y),
                    Vpunpckhqdq => _mm_unpackhi_epi64(x, y),
                    Vpand => _mm_and_si128(x, y),
                    Vpandn => _mm_andnot_si128(x, y),
                    Vpor => _mm_or_si128(x, y),
                    Vpxor => _mm_xor_si128(x, y),
                    Vpackssdw => _mm_packs_epi32(x, y),
                    Vpacksswb => _mm_packs_epi16(x, y),
                    Vpackusdw => _mm_packus_epi32(x, y),
                    Vpackuswb => _mm_packus_epi16(x, y),
                    Vpsadbw => _mm_sad_epu8(x, y),
                    Vpmulld => _mm_mullo_epi32(x, y),
                    Vpmullw => _mm_mullo_epi16(x, y),
                    Vpmuludq => _mm_mul_epu32(x, y),
                    Vpmuldq => _mm_mul_epi32(x, y),
                    Vpmaddwd => _mm_madd_epi16(x, y),
                    Vpmaddubsw => _mm_maddubs_epi16(x, y),
                    Vpshufb => _mm_shuffle_epi8(x, y),
                    Vphaddw => _mm_hadd_epi16(x, y),
                    Vphaddd => _mm_hadd_epi32(x, y),
                    Vphsubw => _mm_hsub_epi16(x, y),
                    Vphsubd => _mm_hsub_epi32(x, y),
                    Vpmulhw => _mm_mulhi_epi16(x, y),
                    Vpmulhuw => _mm_mulhi_epu16(x, y),
                    Vpmulhrsw => _mm_mulhrs_epi16(x, y),
                    Vpavgb => _mm_avg_epu8(x, y),
                    Vpavgw => _mm_avg_epu16(x, y),
                    Vphaddsw => _mm_hadds_epi16(x, y),
                    Vphsubsw => _mm_hsubs_epi16(x, y),
                    Vpminub => _mm_min_epu8(x, y),
                    Vpminsb => _mm_min_epi8(x, y),
                    Vpmaxub => _mm_max_epu8(x, y),
                    Vpmaxsb => _mm_max_epi8(x, y),
                    Vpaddusb => _mm_adds_epu8(x, y),
                    Vpaddsb => _mm_adds_epi8(x, y),
                    Vpsubusb => _mm_subs_epu8(x, y),
                    Vpsubsb => _mm_subs_epi8(x, y),
                    Vpabsb => _mm_abs_epi8(x),
                    Vpsignb => _mm_sign_epi8(x, y),
                    Vpmovzxbw => _mm_cvtepu8_epi16(load(&a, lane >> 1)),
                    Vpmovsxbw => _mm_cvtepi8_epi16(load(&a, lane >> 1)),
                    Vpmovzxbd => _mm_cvtepu8_epi32(load(&a, lane >> 2)),
                    Vpmovsxbd => _mm_cvtepi8_epi32(load(&a, lane >> 2)),
                    Vpmovzxbq => _mm_cvtepu8_epi64(load(&a, lane >> 3)),
                    Vpmovsxbq => _mm_cvtepi8_epi64(load(&a, lane >> 3)),
                    Vpminuw => _mm_min_epu16(x, y),
                    Vpminsw => _mm_min_epi16(x, y),
                    Vpmaxuw => _mm_max_epu16(x, y),
                    Vpmaxsw => _mm_max_epi16(x, y),
                    Vpaddusw => _mm_adds_epu16(x, y),
                    Vpaddsw => _mm_adds_epi16(x, y),
                    Vpsubusw => _mm_subs_epu16(x, y),
                    Vpsubsw => _mm_subs_epi16(x, y),
                    Vpabsw => _mm_abs_epi16(x),
                    Vpsignw => _mm_sign_epi16(x, y),
                    Vpmovzxwd => _mm_cvtepu16_epi32(load(&a, lane >> 1)),
                    Vpmovsxwd => _mm_cvtepi16_epi32(load(&a, lane >> 1)),
                    Vpmovzxwq => _mm_cvtepu16_epi64(load(&a, lane >> 2)),
                    Vpmovsxwq => _mm_cvtepi16_epi64(load(&a, lane >> 2)),
                    Vpminud => _mm_min_epu32(x, y),
                    Vpminsd => _mm_min_epi32(x, y),
                    Vpmaxud => _mm_max_epu32(x, y),
                    Vpmaxsd => _mm_max_epi32(x, y),
                    Vpabsd => _mm_abs_epi32(x),
                    Vpsignd => _mm_sign_epi32(x, y),
                    Vpmovzxdq => _mm_cvtepu32_epi64(load(&a, lane >> 1)),
                    Vpmovsxdq => _mm_cvtepi32_epi64(load(&a, lane >> 1)),
                    Vpsllw => _mm_sll_epi16(x, count),
                    Vpsrlw => _mm_srl_epi16(x, count),
                    Vpsraw => _mm_sra_epi16(x, count),
                    Vpslld => _mm_sll_epi32(x, count),
                    Vpsrld => _mm_srl_epi32(x, count),
                    Vpsrad => _mm_sra_epi32(x, count),
                    Vpsllq => _mm_sll_epi64(x, count),
                    Vpsrlq => _mm_srl_epi64(x, count),
                    _ => return None,
                };
                // SAFETY: exactly one lane within the local result.
                unsafe { _mm_storeu_si128(out.0.as_mut_ptr().add(lane).cast(), z) };
            }
        }
    }
    Some(out)
}
