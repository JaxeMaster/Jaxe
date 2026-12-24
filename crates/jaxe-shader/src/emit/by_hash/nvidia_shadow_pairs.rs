// Ported from larp-bandaid and larp-ghostx (GPL-3.0-or-later): `by_hash/tiled_shadow_pairs.rs`, `by_hash/whole.rs`.
// The entries of `by_hash::NVIDIA_SHADOW_PAIRS`: data only (see `by_hash/whole.rs` for the
// tiled shadow programs' wave-wide values). In a form that gives each half-wave its own values
// these leave 16 x 16-pixel stair steps where tiles meet (larp #2549, RTX 4070 SUPER; bandaid:
// native Windows, RTX 40 and 50).
&[
    0x65de_113e_23fa_4fdd, // CS_ShadowRenderTiledMisc
    0x466e_c41d_3f9d_24c0, // CS_ShadowRenderTiledMiscPPPC
    0x56f3_bf2d_9388_e5a7, // CS_ShadowRenderTiledMiscCBPPPC
    0x31d7_0320_7b51_549a, // CS_ShadowRenderTiledMiscAlpha
    0x240c_b516_c1af_0bc3, // CS_ShadowRenderTiledMiscHair
    0xb4b0_4272_3270_7598, // CS_ShadowRenderTiledMiscHairPPPC
    0x1d44_a723_bdeb_bf27, // CS_ShadowRenderTiledMiscHairAlpha
    0xabd7_a221_0689_8c66, // CS_ShadowRenderTiledMiscHairAlphaPPPC
    0x191e_caed_66ee_a3b1, // CS_ShadowRenderTiledCascades
    0xab54_55fc_6abb_804f, // CS_ShadowRenderTiledCascadesAlpha
    0xd7db_5773_1ada_919b, // CS_ShadowRenderTiledCascadesAlphaPPPC
]
