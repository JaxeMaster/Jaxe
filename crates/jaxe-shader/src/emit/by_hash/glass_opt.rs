//! Opt-in cleanup for two guarded PS_Textured_Eight pixel programs. Keep the
//! RX 6000 compute compiler path and the descriptor and discard policy intact.
use crate::emit::{self, bitcode::opt};
use std::{cell::Cell, sync::LazyLock};

const WINDOWS: u64 = 0xb375_6505_5f2f_7d3b;
const VEHICLE: u64 = 0xc5d4_ff74_b695_d1f2;
const RX6000_MASK: u32 = 196_863;

thread_local! {
    static ACTIVE: Cell<Option<(u64, u32)>> = const { Cell::new(None) };
}

pub(in crate::emit) fn active() -> Option<u32> {
    let (hash, passes) = ACTIVE.get()?;
    (super::current_hash() == hash).then_some(passes)
}

pub(in crate::emit) fn with_passes<T>(hash: u64, passes: u32, emit: impl FnOnce() -> T) -> T {
    struct Restore(Option<(u64, u32)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }
    let _restore = Restore(ACTIVE.replace(Some((hash, passes))));
    emit()
}

fn requested(word: &str, hash: u64) -> bool {
    matches!(
        (word.trim(), hash),
        ("windows" | "both", WINDOWS) | ("vehicle" | "both", VEHICLE)
    )
}

/// The hash covers the entire container, including its stage. Both cache
/// lookup and emission use this same decision. Never promote a user mask
/// or combine this experiment with a per-lane descriptor override.
pub fn passes(hash: u64) -> Option<u32> {
    if !matches!(hash, WINDOWS | VEHICLE) {
        return None;
    }
    static MODE: LazyLock<String> =
        LazyLock::new(|| std::env::var("JAXE_RX6000_GLASS_OPT").unwrap_or_default());
    if !requested(&MODE, hash)
        || emit::base_shader_opt() != RX6000_MASK
        || !emit::guard_pixel_lanes()
        || emit::heap_nonuniform_programs().contains(&hash)
    {
        return None;
    }
    // Keep the new load widening, cross-block loads and guard elimination
    // passes off. The AMD first-lane and non-uniform protections still apply.
    Some(RX6000_MASK | opt::NEW | opt::INT_RANGE | opt::IDIOMS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_glass_emission_restores_the_original_optimizer() {
        let _glass = super::super::enter_hash(WINDOWS);
        let base = emit::shader_opt();
        let trial = RX6000_MASK | opt::NEW | opt::INT_RANGE | opt::IDIOMS;
        let result = with_passes(WINDOWS, trial, || {
            assert_eq!(emit::shader_opt(), trial);
            {
                let _compute = super::super::enter_hash(0x0a5e_cfee_6b79_e13b);
                assert_eq!(emit::shader_opt(), base);
            }
            assert_eq!(emit::shader_opt(), trial);
            Err::<(), _>("retry")
        });
        assert!(result.is_err());
        assert_eq!(emit::shader_opt(), base);
    }

    #[test]
    fn glass_cleanup_requires_an_explicit_matching_pixel_program() {
        for (word, window, vehicle) in [
            ("", false, false),
            ("auto", false, false),
            ("off", false, false),
            ("unknown", false, false),
            ("windows", true, false),
            ("vehicle", false, true),
            ("both", true, true),
        ] {
            assert_eq!(requested(word, WINDOWS), window);
            assert_eq!(requested(word, VEHICLE), vehicle);
            for other in [0, 0x59b1_ba49_4f18_c894, 0x0a5e_cfee_6b79_e13b] {
                assert!(!requested(word, other));
                assert_eq!(passes(other), None);
            }
        }
    }
}
