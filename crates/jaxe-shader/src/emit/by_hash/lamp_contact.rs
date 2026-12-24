// Ported from larpcity/larp 6046b2c1 (#716, DanteP and lukaslw-lab), by_hash/lamp_contact.rs. GPL-3.0-or-later.
// The entries of `by_hash::LAMP_CONTACT`: data only, read by the code there.
//
// `CS_GenerateShadowMasks*` draw the shadows of local lights into the screen's masks. Behind the shadow
// map's result they march 12 samples through the screen's depth toward the light, moved at random per
// pixel and frame, and multiply the two. The title's own upscaler averages that grain away; under DLSS and
// FSR lit ground under a lamp flickers with black dots. The march is skipped, with a result of 1, for a
// light whose bit 16 is clear: `s_and_b32 s, s, 0x10000`, `s_cmp_eq_u32 s, 0`, `s_cbranch_scc1`. Each
// entry makes that branch `s_branch`.
&[
    Code { len: 32000, fnv: 0x8708_60ae_124f_5e52, from: 0x6724, to: 0x6728, every_host: true, words: &[0xBF82_0246] }, // 0a5ecfee6b79e13b CS_GenerateShadowMasks_HairOnly
    Code { len: 31808, fnv: 0x3fa6_5cf5_3ea5_873a, from: 0x66a4, to: 0x66a8, every_host: true, words: &[0xBF82_0242] }, // 12b0005a30bc18a9 CS_GenerateShadowMasks_Raytraced
    Code { len: 35648, fnv: 0x12d7_c9c6_f710_dfbd, from: 0x6678, to: 0x667c, every_host: true, words: &[0xBF82_02C3] }, // 208e39fafbdf639d CS_GenerateShadowMasks_Checkerboard
    Code { len: 35712, fnv: 0xb6e6_48d7_6401_6f9a, from: 0x66a8, to: 0x66ac, every_host: true, words: &[0xBF82_02C3] }, // 5cf00dc39042edaf CS_GenerateShadowMasks_Checkerboard_NoHair
    Code { len: 35264, fnv: 0x2dd6_71a2_93de_3418, from: 0x6de8, to: 0x6dec, every_host: true, words: &[0xBF82_02C3] }, // b53dd5baea7ac7da CS_GenerateShadowMasks_RaytracedCheckerboard
    Code { len: 31936, fnv: 0x5dbe_0b93_a1d6_b7b4, from: 0x66f4, to: 0x66f8, every_host: true, words: &[0xBF82_0246] }, // bc76c37f9fa3672b CS_GenerateShadowMasks
]
