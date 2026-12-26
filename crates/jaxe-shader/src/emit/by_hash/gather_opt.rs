//! RX 6000 integer simplification for Gather_Classified_18 and _19.
//! Do not turn on the newer optimizer for all RX 6000 compute programs.
use crate::emit::{self, bitcode::opt};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Set once during device initialization after checking the actual DXGI adapter.
/// Only the two selected programs include the effective mask in their cache key.
pub fn set_rx6000_gather_opt(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

const CLASSIFIED_18: u64 = 0x776d_835d_a5ff_a646;
const CLASSIFIED_19: u64 = 0x87df_9971_1607_dd60;
const RX6000_MASK: u32 = 196_863;

/// Use the same selection for the per-program cache key and emission.
/// Keep the original load widths, guard policy and first-lane protection.
pub fn passes(hash: u64) -> Option<u32> {
    if !matches!(hash, CLASSIFIED_18 | CLASSIFIED_19)
        || !ENABLED.load(Ordering::Relaxed)
        || !emit::rx6000_live_lanes()
        || !emit::heap_first_lane()
        || emit::base_shader_opt() != RX6000_MASK
        || emit::heap_nonuniform_programs().contains(&hash)
    {
        return None;
    }
    Some(RX6000_MASK | opt::NEW | opt::INT_RANGE | opt::IDIOMS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_mask_is_scoped_to_the_active_compute_hash_even_on_error() {
        let _current = super::super::enter_hash(CLASSIFIED_18);
        let base = emit::shader_opt();
        let mask = RX6000_MASK | opt::NEW | opt::INT_RANGE | opt::IDIOMS;
        assert_eq!(mask & (opt::WIDE | opt::GUARDS | opt::DOM_LOADS), 0);
        let result = super::super::glass_opt::with_passes(CLASSIFIED_18, mask, || {
            assert_eq!(emit::shader_opt(), mask);
            let _nested = super::super::enter_hash(CLASSIFIED_19);
            assert_eq!(emit::shader_opt(), base);
            Err::<(), _>("retry")
        });
        assert!(result.is_err());
        assert_eq!(emit::shader_opt(), base);
    }
}
