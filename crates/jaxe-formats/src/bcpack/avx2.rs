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

#[target_feature(enable = "avx2")]
pub(super) unsafe fn decode(tables: &Tables, lanes: &mut [Lane], mut active: u32) {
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
