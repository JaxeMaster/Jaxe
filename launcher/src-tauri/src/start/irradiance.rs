//! `-IrradianceLimit`: the lighting experiment with its copies, barriers and counters: `Set-IrradianceLimitProfile`
//! with the shaders of this distribution. (The archive with an engine of its own keeps its PowerShell script.)

use std::sync::LazyLock;

use regex::Regex;

use crate::launch::Plan;
use crate::launch::policy::set_radeon_lighting;
use crate::pairs::Pairs;

pub fn apply(plan: &mut Plan) {
    static CAP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b\d+ fps\b").expect("a valid pattern"));
    plan.env.remove("JAXE_SHADER_REPLACE");
    plan.env.set("JAXE_RADEON_LIGHTING", "1");
    for (key, value) in [
        ("frame_rate", "0"),
        ("taa", "default"),
        ("reflection_quality", "default"),
        ("full_size_reflections", "off"),
        ("directional_shadow_quality", "default"),
        ("motion_blur", "default"),
        ("upscaler_sharpening", "0.4"),
    ] {
        plan.game.set(key, value);
    }
    // The run it repeats is from before the launcher wrote these.
    plan.game.remove("local_shadow_quality");
    plan.game.remove("tex_lod_scale_global");
    plan.summary =
        CAP.replace_all(&plan.summary, "uncapped").into_owned() + ", irradiance limit trace";
    // Nothing of the player's own is in this run.
    set_radeon_lighting(&mut plan.env, &mut Pairs::default());
    plan.env.set("JAXE_PRELOAD_THREADS", "24");
    plan.env.set("JAXE_LOG", "info");
    plan.env.set("JAXE_FRAME_RATE", "0");
    plan.env.remove("JAXE_LIGHTING_TAA");
}
