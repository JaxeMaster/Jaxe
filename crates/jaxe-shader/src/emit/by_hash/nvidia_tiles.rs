&[
    // Ported from larp-bandaid crates/larp-shader/src/emit/tile_balance.rs. GPL-3.0-or-later.
    // CS_ShadowTileBalanceRTCost, 7b2c3c1db2298f44: which shadow tiles are traced and which are
    // drawn. It fills the 12 registers v11..v22 with slices 1 to 12 of a volume texture, reads a
    // range v28..=v29 from slice 0, and its loop (0x14c0 to 0x2c1c) reads entry i of the 12 for
    // each i of the range (`v_movrels_b32` at 0x14e4). On the PC some lanes read a range that
    // ends past 11 and go on over unrelated registers up to the translation's loop limit.
    // The end becomes min(v29, 11): the compare of 0x114c moves to 0x116c, which wrote 0 to a
    // v42 that is 0 already (0x112c). Nothing between the two reads VCC or v29, and VCC is
    // first read at 0x1170. A range within the 12 entries gives what it gave.
    Code { len: 11648, fnv: 0xeb7c_72a6_9ce3_49c3, from: 0x114c, to: 0x1150, every_host: false, words: &[0x263A_3A8B] }, // v_min_u32 v29, 11, v29
    Code { len: 11648, fnv: 0xeb7c_72a6_9ce3_49c3, from: 0x116c, to: 0x1170, every_host: false, words: &[0x7D88_3B1C] }, // v_cmp_gt_u32 vcc, v28, v29
    // Ported from GimzzyLarp PR #112 (after frizzynero's Whiskey 0.1.1 by way of VODKA). GPL-3.0-or-later.
    // CS_DepthProcessingHBO, 2f03a2df10503cef: the byte that says what a 16x16 tile of the sun's
    // shadow holds. s20 is an OR over the wave of four-bit classes, shifted into the byte's high
    // half without a mask: with more bits in it the store saturates to 255, whose bit 1 reads as
    // "all sky", and the tile is left out (a dark square). s9 takes the four bits before 0x1334
    // loads over s20, and is packed with s8 as before.
    Code { len: 7424, fnv: 0x7c6d_ae8c_1b0c_607b, from: 0x1330, to: 0x1334, every_host: true, words: &[0x8709_8F14] }, // s_and_b32 s9, s20, 15
    Code { len: 7424, fnv: 0x7c6d_ae8c_1b0c_607b, from: 0x1354, to: 0x1358, every_host: true, words: &[0x98AE_0809] }, // s_lshl4_add_u32 s46, s9, s8
    // CS_ShadowRenderTiledCascadesAlphaCBPPPC, f133e35efed2a48a. It parks SGPRs in the lanes of v86
    // and nothing else, and uses two lanes twice: lane 4 for s55 and for half of the lane mask
    // s[0:1] (0x68b8 to 0x967c), lane 21 for s84 and for half of the masks saved at 0x7edc and
    // 0xcd74. Such a mask comes back as two scalars (`ir::unspill` moves a pair of lanes only when
    // every save and restore of the two come together), which waves of 32 lanes refuse. The first
    // mask goes to lanes 23 and 24 and s84 to lane 25, all unused, so every parked mask has two
    // lanes of its own. (larp commit 2fb7dd36 finds such pairs in any program's code, and gives this
    // one the same translation. The transmission volumetrics have them too, but translate as is.)
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x2a20, to: 0x2a24, every_host: false, words: &[0x0001_3254] }, // v_writelane_b32 v86, s84, 25
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x37d0, to: 0x37d4, every_host: false, words: &[0x0001_3356] }, // v_readlane_b32 s84, v86, 25
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x68bc, to: 0x68c0, every_host: false, words: &[0x0001_2E00] }, // v_writelane_b32 v86, s0, 23
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x68c4, to: 0x68c8, every_host: false, words: &[0x0001_3001] }, // v_writelane_b32 v86, s1, 24
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x9678, to: 0x967c, every_host: false, words: &[0x0001_2F56] }, // v_readlane_b32 s0, v86, 23
    Code { len: 169536, fnv: 0x4b83_83b7_f3bb_a33c, from: 0x9680, to: 0x9684, every_host: false, words: &[0x0001_3156] }, // v_readlane_b32 s1, v86, 24
]
