//! Selection for CS_ScreenProbes_ActivateRays. The launcher still owns the
//! optimizer mask. In particular, never put RX 6000 on the new optimizer
//! to enable a pass. The program rule keys the cache on the resolved pair.

use std::sync::OnceLock;

pub(super) const ACTIVATE_RAYS: u64 = 0x39f0_e9ae_b156_a61c;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Passes {
    pub place: bool,
    pub split: bool,
}

const BASE: Passes = Passes {
    place: false,
    split: false,
};
const SPLIT: Passes = Passes {
    place: false,
    split: true,
};
const PLACE: Passes = Passes {
    place: true,
    split: false,
};
const BOTH: Passes = Passes {
    place: true,
    split: true,
};

fn requested(word: Option<&str>) -> Passes {
    match word.map(str::trim) {
        None | Some("" | "auto" | "both") => BOTH,
        Some("split") => SPLIT,
        Some("place") => PLACE,
        _ => BASE,
    }
}

fn selected() -> Passes {
    static PASSES: OnceLock<Passes> = OnceLock::new();
    *PASSES.get_or_init(|| requested(std::env::var("JAXE_PROBE_OPT").ok().as_deref()))
}

/// Auto enables splitting only for ray activation. Explicit
/// JAXE_SPLIT_JOINS still controls split and loop folding together.
pub(super) fn split(hash: u64, manual: Option<u8>) -> u8 {
    manual.unwrap_or_else(|| u8::from(hash == ACTIVATE_RAYS && selected().split))
}

pub(super) fn place(hash: u64) -> bool {
    (hash == ACTIVATE_RAYS && selected().place)
        || (super::rdna4::enabled(super::rdna4::PLACE) && super::rdna4::placement(hash))
}

pub(super) fn feed(hash: u64, f: &mut super::by_hash::Feed) -> bool {
    if hash != ACTIVATE_RAYS && !place(hash) {
        return false;
    }
    let place = place(hash);
    let split = super::split_asked_for(hash) != 0;
    if !(place || split) {
        return false;
    }
    f.u64(11);
    f.bool(place);
    f.bool(split);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_and_unset_select_both_passes() {
        assert_eq!(requested(None), BOTH);
        assert_eq!(requested(Some("")), BOTH);
        assert_eq!(requested(Some("auto")), BOTH);
    }

    #[test]
    fn trials_can_disable_either_pass_without_changing_the_optimizer() {
        for (word, expected) in [
            ("base", BASE),
            ("0", BASE),
            ("split", SPLIT),
            ("place", PLACE),
            ("both", BOTH),
            ("bad", BASE),
        ] {
            assert_eq!(requested(Some(word)), expected);
        }
        assert_eq!(split(ACTIVATE_RAYS, Some(0)), 0);
        assert_eq!(split(ACTIVATE_RAYS, Some(2)), 2);
        assert_eq!(split(ACTIVATE_RAYS + 1, None), 0);
        assert!(!place(ACTIVATE_RAYS + 1));
    }
}
