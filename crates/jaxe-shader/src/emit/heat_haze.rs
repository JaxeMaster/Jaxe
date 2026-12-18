//! Heat haze left out at the player's request (`JAXE_HEAT_HAZE=0`).
//!
//! Ported from VODKA (crates/larp-shader/src/emit/postfx.rs, GPL-3.0, skuza,
//! git.gtahub.st/skuza/vodka), whose screen-effect matchers came from Darner (TrustNo1,
//! git.gtahub.st/trustno1/Darner). Only its heat haze part is taken here, matcher for
//! matcher and constant for constant.
//!
//! The game's own heat haze programs already have a path for "no heat haze": the four
//! `PS_EarlyComposite_HeatHaze_*` pixel programs and the two
//! `CS_*ApplyDiffusionInScattering_HeatHaze` compute programs test the haze's strength
//! and skip the distortion when it is zero. With the switch off, the console code is
//! patched before translation so that every lane takes that path: the picture is
//! composited and the sky's in-scattering is applied as before, without the shimmer.
//!
//! Only a program whose container names `HeatHaze` and that has exactly the shape
//! looked for is patched; any other is left as it is, and so is a program a code rule
//! by hash applies to ([`super::by_hash`]), whose rule is keyed by the code as stored.
//! With the switch unset nothing changes. The shader cache keys each patched program
//! by it ([`super::by_hash::rules_for`]).

use std::sync::OnceLock;

use crate::gfx10::{self, Fields, Operand};
use crate::native::{HwStage, NativeProgram};

/// Whether heat haze is left out (`JAXE_HEAT_HAZE` is `0` or `off`), read once.
pub(super) fn left_out() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        std::env::var("JAXE_HEAT_HAZE")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off"))
    })
}

/// Whether `container` is one of the heat haze programs' (cheap test first).
fn named(container: &[u8]) -> bool {
    container.len() <= 16_384 && container.windows(8).any(|w| w == b"HeatHaze")
}

/// `PS_EarlyComposite_HeatHaze_*` (`Simple`, `Double` and their `Downsample`
/// forms): the haze's strength constants at CB offset `0x118` are tested, the
/// undistorted `(uv.x, uv.y)` preloaded into the export VGPRs, and the whole
/// 8-sample noise distortion guarded by `s_cbranch_vccnz +rel`. That branch made
/// unconditional (`s_branch +rel`) takes the program's own no-haze path.
fn early_composite_branch(native: &NativeProgram) -> Option<(usize, u32)> {
    if native.stage != HwStage::Ps {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    insns.windows(11).find_map(|w| {
        let [
            load,
            wait,
            or,
            cmp,
            csel,
            mov_f,
            vcmp,
            mov_y,
            mov_x,
            andn2,
            branch,
        ] = w
        else {
            return None;
        };
        if load.name() != Some("s_buffer_load_dwordx2")
            || wait.name() != Some("s_waitcnt")
            || or.name() != Some("s_or_b32")
            || cmp.name() != Some("s_cmp_lg_u32")
            || csel.name() != Some("s_cselect_b32")
            || mov_f.name() != Some("v_mov_b32")
            || vcmp.name() != Some("v_cmp_eq_u32")
            || mov_y.name() != Some("v_mov_b32")
            || mov_x.name() != Some("v_mov_b32")
            || andn2.name() != Some("s_andn2_b64")
            || branch.name() != Some("s_cbranch_vccnz")
        {
            return None;
        }
        let Fields::Smem {
            data: Some(Operand::Scalar { dwords: 2, .. }),
            offset: 0x118,
            ..
        } = load.fields(native.wave64)
        else {
            return None;
        };
        let &[word] = branch.words.as_slice() else {
            return None;
        };
        let rel = word & 0xffff;
        if word >> 16 != 0xbf87 || rel == 0 || rel >= 0x8000 {
            return None;
        }
        Some((branch.offset, 0xbf82_0000 | rel))
    })
}

/// `CS_ApplyDiffusionInScattering_HeatHaze` and its `Indirect` form: lanes split
/// into a no-haze `if` (`v_mov_b32 v<h>, 0`) and a haze `else` holding the 6-sample
/// noise distortion behind the `1e-5` strength threshold, before the sky's
/// in-scattering. Every active lane is sent down the `if` (`s_and_saveexec_b64
/// s[d:d+1], vcc` becomes `s_mov_b64 s[d:d+1], exec`; `v_cmpx_eq_u32 exec, 0, v<m>`
/// becomes `s_nop`): the haze factor is 0, `vcc` is kept, and the scattering runs as
/// before.
fn scattering_guard(native: &NativeProgram) -> Option<(usize, u32)> {
    const THRESHOLD: u32 = 0x3727_c5ac; // 1e-5
    const NOP: u32 = 0xbf80_0000;
    if native.stage != HwStage::Cs {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    let has_threshold = insns
        .iter()
        .any(|i| i.name() == Some("v_cmpx_lt_f32") && matches!(i.words.as_slice(), [_, THRESHOLD]));
    if !has_threshold {
        return None;
    }
    insns.windows(6).find_map(|w| {
        let [guard, skip_if, zero, wait, flip, skip_else] = w else {
            return None;
        };
        if skip_if.name() != Some("s_cbranch_execz")
            || skip_if.words.first().copied() != Some(0xbf88_0002)
            || zero.name() != Some("v_mov_b32")
            || !matches!(zero.words.as_slice(), &[z] if z & 0xfe01_ffff == 0x7e00_0280)
            || wait.name() != Some("s_waitcnt")
            || flip.name() != Some("s_andn2_b64")
            || skip_else.name() != Some("s_cbranch_execz")
        {
            return None;
        }
        let &[else_w] = skip_else.words.as_slice() else {
            return None;
        };
        let rel = else_w & 0xffff;
        if else_w >> 16 != 0xbf88 || rel < 0x100 || rel >= 0x8000 {
            return None;
        }
        let &[gw] = guard.words.as_slice() else {
            return None;
        };
        if guard.name() == Some("s_and_saveexec_b64") && gw & 0xff80_ffff == 0xbe80_246a {
            let sdst = (gw >> 16) & 0x7f;
            return Some((guard.offset, 0xbe80_047e | (sdst << 16)));
        }
        if guard.name() == Some("v_cmpx_eq_u32") && gw & 0xfffe_00ff == 0x7da4_0080 {
            return Some((guard.offset, NOP));
        }
        None
    })
}

/// The word leaving heat haze out of `native` changes: byte offset and replacement.
fn patch(native: &NativeProgram) -> Option<(usize, u32)> {
    if super::by_hash::has_code_rule(&native.code) {
        return None;
    }
    early_composite_branch(native).or_else(|| scattering_guard(native))
}

/// The patch [`apply`] makes to the program of `container`, if heat haze is left out
/// and it is one of the heat haze programs: what the shader cache keys it by.
pub(super) fn patch_for(container: &[u8], native: &NativeProgram) -> Option<(usize, u32)> {
    (left_out() && named(container))
        .then(|| patch(native))
        .flatten()
}

/// Leaves heat haze out of `native`, the program of `container`, when asked.
pub(super) fn apply(container: &[u8], native: &mut NativeProgram) {
    if let Some((at, word)) = patch_for(container, native) {
        native.code[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENDPGM: u32 = 0xbf81_0000;
    const NOP: u32 = 0xbf80_0000;
    const WAIT: u32 = 0xbf8c_0000;

    fn program(stage: HwStage, head: &[u32], skip: usize) -> NativeProgram {
        let mut words = head.to_vec();
        words.resize(words.len() + skip, NOP);
        words.push(ENDPGM);
        NativeProgram {
            stage,
            wave64: true,
            vgprs: 64,
            layout: Vec::new(),
            used: Vec::new(),
            io: Default::default(),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    fn name_at(p: &NativeProgram, at: usize) -> &'static str {
        let insns = gfx10::decode(&p.code).unwrap();
        insns
            .iter()
            .find(|i| i.offset == at)
            .unwrap()
            .name()
            .unwrap()
    }

    fn patched(mut p: NativeProgram) -> (Option<(usize, u32)>, NativeProgram) {
        let found = patch(&p);
        if let Some((at, word)) = found {
            p.code[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        (found, p)
    }

    #[test]
    fn early_composite_guard_becomes_a_branch() {
        let ps = program(
            HwStage::Ps,
            &[
                0xf424_0016,
                0xfa00_0118, // s_buffer_load_dwordx2 s[0:1], s[44:47], 0x118
                WAIT,
                0x8800_0100, // s_or_b32 s0, s0, s1
                0xbf07_8000, // s_cmp_lg_u32 s0, 0
                0x8500_80c1, // s_cselect_b32 s0, -1, 0
                0x7e0a_0200, // v_mov_b32 v5, s0
                0x7d84_0ac1, // v_cmp_eq_u32 vcc, -1, v5
                0x7e0a_0302, // v_mov_b32 v5, v2
                0x7e0e_0300, // v_mov_b32 v7, v0
                0x8aea_6a7e, // s_andn2_b64 vcc, exec, vcc
                0xbf87_012a, // s_cbranch_vccnz +0x12a
            ],
            0x12a,
        );
        let (found, ps) = patched(ps);
        assert_eq!(found, Some((44, 0xbf82_012a)));
        assert_eq!(name_at(&ps, 44), "s_branch");
    }

    #[test]
    fn scattering_lanes_all_take_the_no_haze_side() {
        let direct = program(
            HwStage::Cs,
            &[
                0xbeca_246a, // s_and_saveexec_b64 s[74:75], vcc
                0xbf88_0002, // s_cbranch_execz +2
                0x7e12_0280, // v_mov_b32 v9, 0
                0xbf8c_3f70, // s_waitcnt vmcnt(0)
                0x8afe_7e4a, // s_andn2_b64 exec, s[74:75], exec
                0xbf88_015e, // s_cbranch_execz +0x15e
                0x7c22_24ff,
                0x3727_c5ac, // v_cmpx_lt_f32 exec, 1e-5, v18
            ],
            0x15e,
        );
        let (found, direct) = patched(direct);
        assert_eq!(found, Some((0, 0xbeca_047e)));
        assert_eq!(name_at(&direct, 0), "s_mov_b64");

        let indirect = program(
            HwStage::Cs,
            &[
                0x7da4_1080, // v_cmpx_eq_u32 exec, 0, v8
                0xbf88_0002, // s_cbranch_execz +2
                0x7e14_0280, // v_mov_b32 v10, 0
                0xbf8c_3f70, // s_waitcnt vmcnt(0)
                0x8afe_7e4a, // s_andn2_b64 exec, s[74:75], exec
                0xbf88_015d, // s_cbranch_execz +0x15d
                0x7c22_26ff,
                0x3727_c5ac, // v_cmpx_lt_f32 exec, 1e-5, v19
            ],
            0x15d,
        );
        let (found, indirect) = patched(indirect);
        assert_eq!(found, Some((0, NOP)));
        assert_eq!(name_at(&indirect, 0), "s_nop");
    }

    #[test]
    fn other_shapes_are_left_alone() {
        // The scattering shape without the 1e-5 threshold.
        let cs = program(
            HwStage::Cs,
            &[
                0xbeca_246a,
                0xbf88_0002,
                0x7e12_0280,
                0xbf8c_3f70,
                0x8afe_7e4a,
                0xbf88_015e,
            ],
            0x15e,
        );
        assert_eq!(patch(&cs), None);
        // A pixel program's guard on another constant (0x120).
        let ps = program(
            HwStage::Ps,
            &[
                0xf424_0016,
                0xfa00_0120,
                WAIT,
                0x8800_0100,
                0xbf07_8000,
                0x8500_80c1,
                0x7e0a_0200,
                0x7d84_0ac1,
                0x7e0a_0302,
                0x7e0e_0300,
                0x8aea_6a7e,
                0xbf87_012a,
            ],
            0x12a,
        );
        assert_eq!(patch(&ps), None);
        // Only containers that name heat haze.
        assert!(!named(b"PS_Composite"));
        assert!(named(b"..PS_EarlyComposite_HeatHaze_Simple.."));
    }
}
