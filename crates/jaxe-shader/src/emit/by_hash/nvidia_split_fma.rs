// After DropItLikeItsHot 1.4 (`LARP_FMA_SPLIT`) and vodka PR #1225 (0999d634, Jaerin), GPL-3.0-or-later.
// The entries of `by_hash::NVIDIA_SPLIT_FMA`: data only. On an NVIDIA host the fused multiply-adds of
// the tiled shadow programs are a multiply and an add, not DXIL `FMad`, which leaves it to the driver
// whether to fuse. ab5455fc rebuilds a surface's normal from differences of near-equal fused products;
// under `FMad` it came out wrong on NVIDIA, and sunlit surfaces shadowed themselves in 16 x 16-pixel
// squares (the step at the tiles' edges went from +59.7 to -2.3 of 255). Its variants (515 to 2,256
// fused multiply-adds each) are listed with it; that they go wrong too has not been shown.
&[
    0x65de_113e_23fa_4fdd, // CS_ShadowRenderTiledMisc
    0x466e_c41d_3f9d_24c0, // CS_ShadowRenderTiledMiscPPPC
    0x804b_342c_b4b9_d1e9, // CS_ShadowRenderTiledMiscCB
    0x56f3_bf2d_9388_e5a7, // CS_ShadowRenderTiledMiscCBPPPC
    0x31d7_0320_7b51_549a, // CS_ShadowRenderTiledMiscAlpha
    0xfa0b_d10a_35bf_ef3c, // CS_ShadowRenderTiledMiscAlphaPPPC
    0x240c_b516_c1af_0bc3, // CS_ShadowRenderTiledMiscHair
    0xb4b0_4272_3270_7598, // CS_ShadowRenderTiledMiscHairPPPC
    0x1d44_a723_bdeb_bf27, // CS_ShadowRenderTiledMiscHairAlpha
    0xabd7_a221_0689_8c66, // CS_ShadowRenderTiledMiscHairAlphaPPPC
    0x191e_caed_66ee_a3b1, // CS_ShadowRenderTiledCascades
    0xce79_e9eb_a7ae_0348, // CS_ShadowRenderTiledCascadesPPPC
    0xbe6c_e5d8_49d5_1127, // CS_ShadowRenderTiledCascadesCB
    0x20b7_8ee1_2ecd_b57d, // CS_ShadowRenderTiledCascadesCBPPPC
    0xab54_55fc_6abb_804f, // CS_ShadowRenderTiledCascadesAlpha
    0xd7db_5773_1ada_919b, // CS_ShadowRenderTiledCascadesAlphaPPPC
    0x922e_1d0e_e1e1_9a85, // CS_ShadowRenderTiledCascadesAlphaCB
    0xf133_e35e_fed2_a48a, // CS_ShadowRenderTiledCascadesAlphaCBPPPC
]
