// After larp-bandaid and larp-ghostx (GPL-3.0-or-later): `by_hash/whole.rs`, `by_hash/stripped_gone.rs`.
// The entries of `by_hash::NVIDIA_SHADOW_HALVES`: data only. On an NVIDIA host these tiled shadow
// programs run in their stripped forms, with the marks of `by_hash::STRIPPED_GONE`, not as the lane
// pairs `by_hash/whole.rs` gives them: with two console lanes to a thread they need more than the
// card's 255 registers (bandaid) and left whole 16 x 16-pixel tiles dark on some cards (ghostx #432).
&[
    0xf133_e35e_fed2_a48a, // CS_ShadowRenderTiledCascadesAlphaCBPPPC
    0x20b7_8ee1_2ecd_b57d, // CS_ShadowRenderTiledCascadesCBPPPC
    0xce79_e9eb_a7ae_0348, // CS_ShadowRenderTiledCascadesPPPC
    0xfa0b_d10a_35bf_ef3c, // CS_ShadowRenderTiledMiscAlphaPPPC
    0xbe6c_e5d8_49d5_1127, // CS_ShadowRenderTiledCascadesCB
]
