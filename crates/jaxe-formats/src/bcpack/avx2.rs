//! AVX2 rANS arithmetic for the checked decoder's payload rounds.
//!
//! The scalar scheduler still validates headers, tracks the input budget and
//! output backpressure, and checks fragment boundaries and terminal states.
//! The lane batching is adapted from a community BCPack decoder, derived from
//! Texbirds' Foxhound and DropItLikeItsHot (GPL-3.0-or-later).

use super::{Lane, Tables};
use std::arch::x86_64::*;
use std::sync::OnceLock;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::is_x86_feature_detected!("avx2")
            && std::env::var_os("JAXE_BCPACK_AVX2").is_some_and(|v| v == "1")
            && !std::env::var_os("JAXE_BCPACK_SCALAR").is_some_and(|v| v == "1")
    })
}

#[target_feature(enable = "avx512f")]
unsafe fn wide(tables: &Tables, lanes: &mut [Lane], mut active: u32) -> u32 {
    while active.count_ones() >= 16 {
        let mut ids = [0; 16];
        let mut state = [0u32; 16];
        let mut offsets = [0u32; 16];
        let mut freqs = [0u32; 16];
        let mut recips = [0u32; 16];
        let mut bases = [0u32; 16];
        for i in 0..16 {
            let j = active.trailing_zeros() as usize;
            active &= active - 1;
            let lane = &lanes[j];
            let slot = lane.x as u16;
            let bucket = Lane::bucket(&tables.models[usize::from(lane.model)], slot);
            ids[i] = j;
            state[i] = lane.x >> 16;
            offsets[i] = u32::from(slot).wrapping_sub(u32::from(bucket.eff_start));
            freqs[i] = u32::from(bucket.eff_freq);
            // A reciprocal of 2^32 (frequency 1) gives q = offset.
            recips[i] = bucket.recip as u32;
            bases[i] = u32::from(bucket.base_sym);
        }

        let load = |a: &[u32; 16]| {
            // SAFETY: exactly 16 packed lane words.
            unsafe { _mm512_loadu_si512(a.as_ptr().cast()) }
        };
        let offset = load(&offsets);
        let recip = load(&recips);
        let freq = load(&freqs);
        let even = _mm512_srli_epi64::<32>(_mm512_mul_epu32(offset, recip));
        let odd = _mm512_mul_epu32(
            _mm512_srli_epi64::<32>(offset),
            _mm512_srli_epi64::<32>(recip),
        );
        let q = _mm512_mask_blend_epi32(0xaaaa, even, odd);
        let unit = _mm512_cmpeq_epi32_mask(freq, _mm512_set1_epi32(1));
        let nonzero = _mm512_cmpneq_epi32_mask(load(&bases), _mm512_setzero_si512());
        let q = _mm512_mask_mov_epi32(q, unit & nonzero, offset);
        let next = _mm512_add_epi32(
            _mm512_mullo_epi32(_mm512_sub_epi32(load(&state), q), freq),
            offset,
        );
        let symbols = _mm512_add_epi32(load(&bases), q);
        // SAFETY: each output array holds 64 bytes.
        unsafe {
            _mm512_storeu_si512(state.as_mut_ptr().cast(), next);
            _mm512_storeu_si512(bases.as_mut_ptr().cast(), symbols);
        }
        for i in 0..16 {
            let lane = &mut lanes[ids[i]];
            lane.x = state[i];
            lane.out = i16::from(bases[i] as u8);
            lane.remaining -= 1;
        }
    }
    active
}

pub(super) fn wide_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::is_x86_feature_detected!("avx512f")
            && std::is_x86_feature_detected!("avx2")
            && std::env::var("JAXE_BCPACK_AVX512").as_deref() != Ok("0")
            && std::env::var("JAXE_BCPACK_SCALAR").as_deref() != Ok("1")
            && std::env::var("JAXE_BCPACK_AVX2").as_deref() != Ok("1")
    })
}

#[target_feature(enable = "avx2")]
pub(super) unsafe fn decode(tables: &Tables, lanes: &mut [Lane], mut active: u32) {
    if active.count_ones() >= 16 && wide_enabled() {
        // SAFETY: feature detection above, the same validated slots as AVX2.
        active = unsafe { wide(tables, lanes, active) };
    }
    while active.count_ones() >= 8 {
        let mut ids = [0; 8];
        let mut state = [0u32; 8];
        let mut offsets = [0u32; 8];
        let mut freqs = [0u32; 8];
        let mut recips = [0u32; 8];
        let mut bases = [0u32; 8];
        for i in 0..8 {
            let j = active.trailing_zeros() as usize;
            active &= active - 1;
            let lane = &lanes[j];
            let slot = lane.x as u16;
            let bucket = Lane::bucket(&tables.models[usize::from(lane.model)], slot);
            ids[i] = j;
            state[i] = lane.x >> 16;
            offsets[i] = u32::from(slot).wrapping_sub(u32::from(bucket.eff_start));
            freqs[i] = u32::from(bucket.eff_freq);
            // A reciprocal of 2^32 (frequency 1) gives q = offset.
            recips[i] = bucket.recip as u32;
            bases[i] = u32::from(bucket.base_sym);
        }

        let load = |a: &[u32; 8]| {
            // SAFETY: a contains exactly one 256-bit vector.
            unsafe { _mm256_loadu_si256(a.as_ptr().cast()) }
        };
        let offset = load(&offsets);
        let recip = load(&recips);
        let freq = load(&freqs);
        let even = _mm256_srli_epi64::<32>(_mm256_mul_epu32(offset, recip));
        let odd = _mm256_mul_epu32(
            _mm256_srli_epi64::<32>(offset),
            _mm256_srli_epi64::<32>(recip),
        );
        let q = _mm256_blend_epi32::<0xaa>(even, odd);
        let unit = _mm256_cmpeq_epi32(freq, _mm256_set1_epi32(1));
        // Bucket 0 folds its frequency down by one but has reciprocal 0
        // and base 0. Only nonzero buckets take the frequency-one case.
        let nonzero = _mm256_cmpgt_epi32(load(&bases), _mm256_setzero_si256());
        let q = _mm256_blendv_epi8(q, offset, _mm256_and_si256(unit, nonzero));
        let next = _mm256_add_epi32(
            _mm256_mullo_epi32(_mm256_sub_epi32(load(&state), q), freq),
            offset,
        );
        let symbols = _mm256_add_epi32(load(&bases), q);
        // SAFETY: both arrays have space for exactly one vector.
        unsafe {
            _mm256_storeu_si256(state.as_mut_ptr().cast(), next);
            _mm256_storeu_si256(bases.as_mut_ptr().cast(), symbols);
        }
        for i in 0..8 {
            let lane = &mut lanes[ids[i]];
            lane.x = state[i];
            lane.out = i16::from(bases[i] as u8);
            lane.remaining -= 1;
        }
    }
    while active != 0 {
        let j = active.trailing_zeros() as usize;
        active &= active - 1;
        let lane = &mut lanes[j];
        let (symbol, next) = Lane::decode_symbol(&tables.models[usize::from(lane.model)], lane.x);
        lane.x = next;
        lane.out = i16::from(symbol);
        lane.remaining -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_matches_scalar_for_all_models_and_partial_batches() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        let tables = Tables::builtin().unwrap();
        for model in 0..super::super::MODELS {
            for active in [0x00ffu32, 0x7f37, 0xffff] {
                for sample in 0..64u32 {
                    let mut lanes = [const { Lane::new(1) }; 16];
                    let mut expected = [None; 16];
                    for (i, lane) in lanes.iter_mut().enumerate() {
                        lane.model = (model + i) as u8 % super::super::MODELS as u8;
                        let slot = 1 + (sample * 1177 + i as u32 * 373) % 65535;
                        lane.x = ((0x101 + sample * 1009) << 16) | slot;
                        if active & (1 << i) != 0 {
                            expected[i] = Some(Lane::decode_symbol(
                                &tables.models[usize::from(lane.model)],
                                lane.x,
                            ));
                        }
                    }
                    // SAFETY: validated above; every active slot is nonzero.
                    unsafe { decode(&tables, &mut lanes, active) };
                    for (lane, expected) in lanes.iter().zip(expected) {
                        if let Some((symbol, next)) = expected {
                            assert_eq!(
                                (lane.out, lane.x, lane.remaining),
                                (i16::from(symbol), next, 0)
                            );
                        } else {
                            assert_eq!(lane.remaining, 1);
                        }
                    }
                }
            }
        }
    }
}

fn fast_bmi2_for(vendor: &[u8; 12], display_family: u32) -> bool {
    !(vendor == b"AuthenticAMD" && display_family < 0x19)
}

fn display_family(eax: u32) -> u32 {
    let base_family = (eax >> 8) & 0xf;
    let ext_family = (eax >> 20) & 0xff;
    if base_family == 0xf {
        base_family + ext_family
    } else {
        base_family
    }
}

fn has_fast_bmi2() -> bool {
    // Older AMD cores implement PEXT in microcode. Keep the override for
    // individual machines where the packed strip decoder still wins.
    let leaf0 = core::arch::x86_64::__cpuid(0);
    let mut vendor = [0u8; 12];
    vendor[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());
    let eax = core::arch::x86_64::__cpuid(1).eax;
    fast_bmi2_for(&vendor, display_family(eax))
}

fn packed_enabled_from(
    bc7_packed: Option<&str>,
    stream_work: Option<&str>,
    scalar: bool,
    has_avx2: bool,
    has_bmi2: bool,
    fast_bmi2: bool,
) -> bool {
    if scalar || !has_avx2 || !has_bmi2 {
        return false;
    }
    match bc7_packed {
        Some(value) => value == "1",
        None => stream_work.is_none_or(|v| v == "1") && fast_bmi2,
    }
}

pub(super) fn packed_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let bc7_packed = std::env::var_os("JAXE_BC7_PACKED");
        let stream_work = std::env::var_os("JAXE_STREAM_WORK");
        let scalar = std::env::var_os("JAXE_BCPACK_SCALAR").as_deref() == Some("1".as_ref());
        let has_avx2 = is_x86_feature_detected!("avx2");
        let has_bmi2 = is_x86_feature_detected!("bmi2");
        let fast_bmi2 = has_avx2 && has_bmi2 && has_fast_bmi2();
        packed_enabled_from(
            bc7_packed.as_deref().map(|v| v.to_str().unwrap_or("")),
            stream_work.as_deref().map(|v| v.to_str().unwrap_or("")),
            scalar,
            has_avx2,
            has_bmi2,
            fast_bmi2,
        )
    })
}

pub(super) fn packed_indices(
    bytes: [u8; 8],
    bits: u8,
    prior: &[i16; 16],
    prior_bits: u8,
    dst: &mut [i16; 16],
) {
    // SAFETY: feature checks are cached, including when called by a unit test.
    if packed_enabled() {
        unsafe { unpack(bytes, bits, prior, prior_bits, dst) }
    } else {
        super::decode_index_set(bytes, bits, prior, prior_bits, dst);
    }
}

#[target_feature(enable = "avx2,bmi2")]
unsafe fn unpack(bytes: [u8; 8], bits: u8, prior: &[i16; 16], prior_bits: u8, dst: &mut [i16; 16]) {
    // The last two pairs are even-first. Extract the two sets of eight
    // nibbles in display order, then expand each byte to two lanes.
    const FIRST: u64 = 0x5555_aaaa_aaaa_aaaa;
    let input = u64::from_le_bytes(bytes);
    let a = _pext_u64(input, FIRST);
    let b = _pext_u64(input, !FIRST);
    let x = _mm_cvtsi64_si128((a | (b << 32)) as i64);
    let pairs = _mm_unpacklo_epi8(x, _mm_srli_si128::<4>(x));
    let low = _mm_and_si128(pairs, _mm_set1_epi8(15));
    let high = _mm_and_si128(_mm_srli_epi16::<4>(pairs), _mm_set1_epi8(15));
    let lanes = _mm256_cvtepu8_epi16(_mm_unpacklo_epi16(low, high));
    let sign = _mm256_sub_epi16(
        _mm256_setzero_si256(),
        _mm256_and_si256(lanes, _mm256_set1_epi16(1)),
    );
    let residual = _mm256_xor_si256(_mm256_srli_epi16::<1>(lanes), sign);
    let shift = _mm_cvtsi32_si128(16 - i32::from(bits));
    let mut sum = _mm256_sll_epi16(residual, shift);
    if (1..=16).contains(&prior_bits) {
        // SAFETY: exactly sixteen i16 values and no alignment requirement.
        let prev = unsafe { _mm256_loadu_si256(prior.as_ptr().cast()) };
        let prev_shift = _mm_cvtsi32_si128(16 - i32::from(prior_bits));
        sum = _mm256_add_epi16(sum, _mm256_sll_epi16(prev, prev_shift));
    }
    // SAFETY: one complete, unaligned 32-byte destination.
    unsafe { _mm256_storeu_si256(dst.as_mut_ptr().cast(), _mm256_sra_epi16(sum, shift)) };
}

#[test]
fn packed_dispatch_follows_streaming_defaults_and_scalar_override() {
    let supported = is_x86_feature_detected!("avx2") && is_x86_feature_detected!("bmi2");
    let scalar = std::env::var_os("JAXE_BCPACK_SCALAR").is_some_and(|v| v == "1");
    let requested = match std::env::var_os("JAXE_BC7_PACKED") {
        Some(value) => value == "1",
        None => {
            std::env::var_os("JAXE_STREAM_WORK").is_none_or(|v| v == "1")
                && has_fast_bmi2()
        }
    };
    assert_eq!(packed_enabled(), requested && supported && !scalar);
}

#[test]
fn cpuid_extends_only_family_f_and_gates_the_bc7_default() {
    for (eax, family, packed) in [
        (0x0087_0f10, 0x17, false),
        (0x00a2_0f12, 0x19, true),
        (0x00b4_0f40, 0x1a, true),
    ] {
        assert_eq!(display_family(eax), family);
        let fast = fast_bmi2_for(b"AuthenticAMD", display_family(eax));
        assert_eq!(packed_enabled_from(None, None, false, true, true, fast), packed);
        assert!(packed_enabled_from(Some("1"), None, false, true, true, fast));
    }
    assert_eq!(display_family(0x00a9_06e9), 6);
}

#[test]
fn fast_bmi2_detects_amd_zen3_plus_and_intel() {
    assert!(!fast_bmi2_for(b"AuthenticAMD", 0x15)); // Excavator
    assert!(!fast_bmi2_for(b"AuthenticAMD", 0x17)); // Zen 1 / Zen+ / Zen 2
    assert!(fast_bmi2_for(b"AuthenticAMD", 0x19)); // Zen 3 / Zen 4
    assert!(fast_bmi2_for(b"AuthenticAMD", 0x1a)); // Zen 5
    assert!(fast_bmi2_for(b"GenuineIntel", 0x06)); // Intel Core/Xeon
    assert!(fast_bmi2_for(b"CentaurHauls", 0x06)); // Non-AMD vendor
}

#[test]
fn packed_enabled_from_respects_overrides_and_amd_family() {
    // Default path follows fast_bmi2 and JAXE_STREAM_WORK.
    assert!(packed_enabled_from(None, None, false, true, true, true));
    assert!(!packed_enabled_from(None, None, false, true, true, false));
    assert!(packed_enabled_from(None, Some("1"), false, true, true, true));
    assert!(!packed_enabled_from(None, Some("0"), false, true, true, true));
    assert!(!packed_enabled_from(None, Some("1"), false, true, true, false));
    // Explicit JAXE_BC7_PACKED overrides the AMD family default and JAXE_STREAM_WORK.
    assert!(packed_enabled_from(Some("1"), Some("0"), false, true, true, false));
    assert!(!packed_enabled_from(Some("0"), Some("1"), false, true, true, true));
    // Scalar override and missing ISA features always disable packed dispatch.
    assert!(!packed_enabled_from(Some("1"), Some("1"), true, true, true, true));
    assert!(!packed_enabled_from(Some("1"), Some("1"), false, false, true, true));
    assert!(!packed_enabled_from(Some("1"), Some("1"), false, true, false, true));
}

#[test]
fn packed_indices_match_scalar_for_all_positions_and_histories() {
    if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("bmi2") {
        return;
    }
    let prior = std::array::from_fn(|i| (i as i16 - 8).wrapping_mul(4137));
    for bits in 1..=4 {
        for prev in [0, 1, 2, 3, 4, 8, 16, 17] {
            for n in 0..=255u8 {
                let input = std::array::from_fn(|i| n.wrapping_add(i as u8 * 27));
                let (mut a, mut b) = ([0; 16], [0; 16]);
                super::decode_index_set(input, bits, &prior, prev, &mut a);
                // SAFETY: checked both features above.
                unsafe { unpack(input, bits, &prior, prev, &mut b) };
                assert_eq!(a, b);
            }
        }
    }
}
