//! How strong the light halos round lamps, the starbursts and the lens ghosts are drawn. The passes that draw them are
//! known by their shader; below full strength the blend unit scales the light they add, so no shader is made again and a
//! change shows at the next frame. At full strength nothing is touched.

use std::sync::atomic::{AtomicU32, Ordering};

use super::draw_state::DrawState;

const VK_BLEND_FACTOR_ONE: u32 = 1;
const VK_BLEND_FACTOR_CONSTANT_COLOR: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Halos,
    Starbursts,
    Ghosts,
}

/// `f32` bits, from 0 to 1.
static STRENGTH: [AtomicU32; 3] = [const { AtomicU32::new(1.0f32.to_bits()) }; 3];

pub fn strength(light: Light) -> f32 {
    f32::from_bits(STRENGTH[light as usize].load(Ordering::Relaxed))
}

pub fn set(light: Light, strength: f32) {
    STRENGTH[light as usize].store(strength.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

/// The pixel shaders by their program id. Each adds its colour to one target. The two other halo shaders, for the
/// shine of eyes and for reflections of lamps, are left alone as in the Windows build.
const PASSES: &[(u32, Light)] = &[
    (0x5c4029c7, Light::Halos),      // PS_corona_cca4efee_Wrapped
    (0xcb542f42, Light::Starbursts), // PS_GlareBlurPass_0_784d6491_Wrapped
    (0xdd8fc99e, Light::Starbursts), // PS_GlareBlurPass_1_784d6491_Wrapped
    (0xb431a01a, Light::Starbursts), // PS_GlareBlurPass_2_784d6491_Wrapped
    (0x8a1c298a, Light::Starbursts), // PS_GlareBlurPass_3_784d6491_Wrapped
    (0x4dd4868e, Light::Starbursts), // PS_GlareBlurPass_4_784d6491_Wrapped
    (0x8adf33cf, Light::Starbursts), // PS_GlareBlurPass_5_784d6491_Wrapped
    (0x338ef3e5, Light::Starbursts), // PS_GlareBlurPass_6_784d6491_Wrapped
    (0x6a86345f, Light::Starbursts), // PS_GlareBlurPass_7_784d6491_Wrapped
    (0xd208a200, Light::Starbursts), // PS_MaskedGlareBlurPass_0_784d6491_Wrapped
    (0x7dd8e097, Light::Starbursts), // PS_MaskedGlareBlurPass_1_784d6491_Wrapped
    (0x1a45b9fd, Light::Starbursts), // PS_MaskedGlareBlurPass_2_784d6491_Wrapped
    (0x6cd9019d, Light::Starbursts), // PS_MaskedGlareBlurPass_3_784d6491_Wrapped
    (0xa94958fe, Light::Starbursts), // PS_MaskedGlareBlurPass_4_784d6491_Wrapped
    (0xe9703a44, Light::Starbursts), // PS_MaskedGlareBlurPass_5_784d6491_Wrapped
    (0x8b2f82ca, Light::Starbursts), // PS_MaskedGlareBlurPass_6_784d6491_Wrapped
    (0x72aa3ef8, Light::Starbursts), // PS_MaskedGlareBlurPass_7_784d6491_Wrapped
    (0x74e6cc33, Light::Ghosts),     // PS_CalculateGhosts_83c1062a_Wrapped
];

pub(super) fn of(program: u32) -> Option<Light> {
    PASSES.iter().find(|(id, _)| *id == program).map(|&(_, light)| light)
}

/// The strength a draw of `light` is scaled by: None at full strength.
pub(super) fn below_full(light: Option<Light>) -> Option<f32> {
    Some(strength(light?)).filter(|&strength| strength < 1.0)
}

/// `state` with the colour it adds to its first target scaled by the blend constant. One that weighs its colour by
/// anything but one stays as it is.
pub(super) fn scaled(state: &DrawState) -> DrawState {
    let mut state = *state;
    let colour = &mut state.blend.equations[0][0];
    if *colour == VK_BLEND_FACTOR_ONE {
        *colour = VK_BLEND_FACTOR_CONSTANT_COLOR;
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_below_full_strength_is_scaled_and_one_at_full_is_not_touched() {
        let [ghosts, starbursts] = [of(0x74e6cc33), of(0xd208a200)];
        assert_eq!((ghosts, starbursts, of(0)), (Some(Light::Ghosts), Some(Light::Starbursts), None));
        assert_eq!(below_full(ghosts), None);
        set(Light::Ghosts, 0.25);
        assert_eq!((below_full(ghosts), below_full(starbursts), below_full(None)), (Some(0.25), None, None));
        set(Light::Ghosts, 1.0);
        assert_eq!(below_full(ghosts), None);

        let mut add = DrawState::default();
        add.blend.equations[0] = [1, 1, 0, 1, 1, 0];
        let mut want = add;
        want.blend.equations[0][0] = VK_BLEND_FACTOR_CONSTANT_COLOR;
        assert_eq!(scaled(&add), want, "only the weight of the new colour");
        add.blend.equations[0][0] = 6;
        assert_eq!(scaled(&add), add, "a colour weighed by its alpha");
    }

    #[test]
    #[ignore = "reads the title's shaders.rpf from config.toml's game"]
    fn the_table_names_every_shipped_lens_pass_and_no_other() {
        use super::super::pipeline::trim_native_piece;
        use super::super::shipped::{Shipped, program_names, source_hash};
        fn by_name(name: &str) -> Option<Light> {
            const FAMILIES: [(&str, Option<Light>); 6] = [
                ("PS_corona_eye_retroreflection_", None),
                ("PS_corona_simple_reflection_", None),
                ("PS_corona_", Some(Light::Halos)),
                ("PS_GlareBlurPass_", Some(Light::Starbursts)),
                ("PS_MaskedGlareBlurPass_", Some(Light::Starbursts)),
                ("PS_CalculateGhosts_", Some(Light::Ghosts)),
            ];
            FAMILIES.iter().find(|(prefix, _)| name.starts_with(prefix)).and_then(|&(_, light)| light)
        }
        let game = jaxe_core::paths::configured("game").expect("game in config.toml");
        let names: std::collections::HashMap<u64, String> = program_names(&game).unwrap().into_iter().collect();
        let db = Shipped::open(&game).unwrap();
        let (mut found, mut wrong) = (std::collections::HashSet::new(), Vec::new());
        for k in 0..db.graphics_count() {
            // The archive holds a few entries with half a stage, which no pipeline is made from.
            let Ok(g) = db.graphics(k) else { continue };
            let Some((code, meta)) = g.pixel else { continue };
            let id = jaxe_shader::spirv::program_id(&trim_native_piece(code, meta));
            let hash = source_hash(meta).map_or(0, |h| u64::from_le_bytes(h[..8].try_into().unwrap()));
            let name = names.get(&hash).map_or("", String::as_str);
            if of(id) != by_name(name) {
                wrong.push(format!("{id:08x} {name}: table {:?}, name {:?}", of(id), by_name(name)));
            }
            if of(id).is_some() {
                found.insert(id);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(found.len(), PASSES.len(), "a listed pass is not in the archive");
    }
}
