//! Script corrections adapted from EngineHook 3.2 by the EngineHook authors,
//! GPL-3.0-or-later, dfd0ad8ef48d512ccb2f67bd3d5d20b14c5ddcca.
//! Source: enginehook-adapter/sites/script-{fix,time}-rows.toml.
//! Each row identifies the script and function and checks its BLAKE3, then
//! the low 64 bits of BLAKE3 over the selected original bytes in edit order.
//! Offsets are relative to the function. Only replacement data is included.

use super::clock::Rule::{self, *};
use super::{Edit, Group::*, Row};

const fn put(offset: usize, bytes: &'static [u8]) -> Edit {
    Edit {
        offset,
        bytes,
        slot: None,
    }
}

const fn load(offset: usize, bytes: &'static [u8], slot: u8) -> Edit {
    Edit {
        offset,
        bytes,
        slot: Some(slot),
    }
}

pub(super) const RULES: &[Rule] = &[
    Count(10.0),
    Count(100.0),
    Count(50.0),
    Step(0.001),
    Step(0.002),
    Step(0.0025),
    Step(0.003),
    Step(0.0035),
    Step(0.004),
    Count(40.0),
    Mark(20.0),
    Count(35.0),
    Mark(100.0),
    Mark(200.0),
    Mark(300.0),
    Count(300.0),
    Count(500.0),
    Count(180.0),
    Count(120.0),
    Count(80.0),
    Count(20.0),
    Mark(45.0),
    Mark(15.0),
    Count(15.0),
    Count(21.0),
    Count(30.0),
    Step(0.03),
    Power(0.8),
    Share(0.125),
    Share(0.025),
    Share(0.0125),
    Share(0.0325),
    Share(0.1),
    Step(0.3),
    Step(0.025),
    Share(0.05),
    Share(0.15),
    Share(0.2),
    Share(0.25),
    Step(0.05),
    Power(1.1),
    Share(0.32),
    Share(0.4),
    Step(0.1),
];

#[rustfmt::skip]
pub(super) static ROWS: &[Row] = &[
    // stunt_jumps
    Row { group: StuntJumps, script: 0x359b4f78, size: 406401, function: 397669..399420,
        digest: "8bea3ddb5327f4d4ca6bf651bc141cb22ce8259256c8fced9f85f55ee30afa78", original: 0x772ee912ba44168b,
        extra: false, edits: &[
            put(141, b"\x1a\x90"), put(145, b"\x25\xb9"), put(149, b"\xa4\xd0\xdd\x0b\x11\x69\x80\x1e"),
        ] },
    // lost_lines
    Row { group: LostLines, script: 0xbafc0738, size: 72489, function: 61182..63681,
        digest: "6308fa142f35bec54c507404e5705f3dcb59b63095c4d0e9ab582902588bcb2f", original: 0x117c0c854922a513,
        extra: false, edits: &[
            put(2293, b"\x10"), put(2299, b"\x10"), put(2303, b"\xc8"),
        ] },
    Row { group: LostLines, script: 0x974213cc, size: 669879, function: 264293..266453,
        digest: "63cd2bc4d5a090a01ebae7b72626896db502f61141a9c24c7b0b9955908b815a", original: 0x4f4629b6bd7f55cf,
        extra: false, edits: &[
            put(1078, b"\x71\x00"),
        ] },
    Row { group: LostLines, script: 0x394f3921, size: 98398, function: 19992..20342,
        digest: "926f608f64884cb184a7e8b16fd5090672cb67c0ee2928447cb525eb21afdd52", original: 0x3ad29b402534921f,
        extra: false, edits: &[
            put(110, b"\x69\x19\xdb\x7a\x08\x69\x19\xe0"),
        ] },
    Row { group: LostLines, script: 0x80b5a349, size: 139013, function: 92103..93006,
        digest: "76dde763320d3dca25881b0820ec0d1ac23cc2ab7c00d80196ed1559ebc65bcc", original: 0x41f505ec2c2cfb8b,
        extra: false, edits: &[
            put(281, b"\x57\x14"), put(550, b"\x57\x14"), put(816, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0x09c642ee, size: 193774, function: 82316..85152,
        digest: "c40b642924337b9d5fd90c4ae2cdbba4304b6241101fbef4e86b9e9556d4ff0a", original: 0x443e6d4bbf2a0723,
        extra: false, edits: &[
            put(520, b"\x57\x14"), put(1894, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0x9edaab12, size: 2350285, function: 1033965..1034899,
        digest: "aac8bd647b58505a848352590dd61d74937246da0bf0e93899d92b251ae985e0", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(92, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0x217ef147, size: 18245, function: 12286..16616,
        digest: "b18f01cf2312143be753e771541df99663b0a5b7d03991141ea3ffbb53916965", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(2238, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0x2ecb03a7, size: 15411, function: 10592..14772,
        digest: "7a3772f26ee588920acc75659c6b1dca67a84148485d31d99f7cffd1ca742c67", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(1808, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0x83ed64dd, size: 18160, function: 13341..17576,
        digest: "f84b525381c2285baffd09596547577dd84a65a3aed2936ff66fd60fd51c071d", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(1891, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0xac68011a, size: 18300, function: 14323..18300,
        digest: "f9acf3861dbfff27b32b2a17287e61a5d32270120b856e210031099a2dd47afa", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(2078, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0xf0399f7a, size: 15593, function: 9788..14163,
        digest: "cca0f4ec9f19d7387fe5167c340fbc53f7598859c82123e9f56861e6dc880a20", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(1936, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0xfd270058, size: 10925, function: 6897..10925,
        digest: "84a467a1af24a3e512e4f6cb4d80af0247d51e779c9cf6712425b4b77fde8c40", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(1561, b"\x57\x14"),
        ] },
    Row { group: LostLines, script: 0xe27526d0, size: 194148, function: 30129..32857,
        digest: "703013b2240b74243cd863a854b74d092548a5f42f882ddd92fa360376251fde", original: 0x4a04ffc368caef5a,
        extra: false, edits: &[
            put(724, b"\xd7\x32"), put(931, b"\xd7\x32"), put(1033, b"\xd7\x32"), put(1134, b"\xd7\x32"),
            put(1336, b"\xd7\x32"), put(1501, b"\xd7\x32"), put(1705, b"\xd7\x32"), put(1871, b"\xd7\x32"),
            put(2075, b"\xd7\x32"), put(2241, b"\xd7\x32"), put(2473, b"\xd7\x32"), put(2682, b"\xd7\x32"),
        ] },
    Row { group: LostLines, script: 0xe27526d0, size: 194148, function: 118335..121309,
        digest: "f83f4ca45b72d4265946ea95a54955013120b2f3ecf345a0c53a1b99a3658a24", original: 0xaeca6fd32cf47102,
        extra: false, edits: &[
            put(1352, b"\xd7\x32"), put(1432, b"\xd7\x32"), put(1512, b"\xd7\x32"), put(2435, b"\xd7\x32"),
        ] },
    Row { group: LostLines, script: 0xe27526d0, size: 194148, function: 168512..170114,
        digest: "f306e7fcc3f8e316ff05e9d701e6bcd3bc4e1a7a92741cd3c637999081abf9d5", original: 0xe9aba1d9695f3a15,
        extra: false, edits: &[
            put(294, b"\xd7\x32"), put(409, b"\x91"), put(492, b"\x91"), put(575, b"\x91"), put(658, b"\x91"),
            put(741, b"\x91"), put(824, b"\x91"), put(895, b"\x91"), put(966, b"\x91"), put(1049, b"\x91"),
            put(1132, b"\x91"), put(1215, b"\x91"), put(1298, b"\x91"), put(1381, b"\x91"), put(1452, b"\x91"),
            put(1520, b"\x91"), put(1588, b"\x91"),
        ] },
    Row { group: LostLines, script: 0x541853b2, size: 846322, function: 165406..171110,
        digest: "baa5199aed40c28945422721a5e208bfc7e0233c53300a5b2eb41758de9cbf75", original: 0x2b41928e58997b81,
        extra: false, edits: &[
            put(1501, b"\xd1\x1c"), put(2664, b"\xd1\x1c"), put(3827, b"\xd1\x1c"),
        ] },
    Row { group: LostLines, script: 0xa21d5243, size: 502927, function: 64682..65531,
        digest: "eadda34f227b0c979e1b731aadc3eba98aa0b56e96a4686fb2a54c319170dcb4", original: 0x9418c3e2790ec540,
        extra: false, edits: &[
            put(452, b"\x0e\xa1"), put(464, b"\x90\x8d\x86\xe6"), put(554, b"\x94\x98"),
            put(566, b"\xc4\x3a\xe8\x85"),
        ] },
    Row { group: LostLines, script: 0xcfbacd79, size: 541192, function: 220043..220866,
        digest: "fd51713ce2a153c982b16e70bba8df1c96771d12869f7efa2552ab533bf2ce33", original: 0x53812807e53e7b24,
        extra: false, edits: &[
            put(740, b"\x1f\xcd\xd5\x2c\x2f\x99\xc1\xb5\x7a\x08\x7d\x93\xd9\x04\x64\x85\x47\xfe\xdd\x0b\xe5\xd3\x20\xa6\xf8\x7a\x08\x89\x82\x89\x89\x82\x89\x1a\x90\x92\x23\x1a\xcd\x11\x2c\x89\xf6\xc2\x85\x94\xa7\xb6\x80\x1e\xb9\x3e\x85\x80\x1e\xb9\x3e\x85\x80\x1e"),
        ] },
    // mission_mixups
    Row { group: MissionMixups, script: 0x9e9018e1, size: 182945, function: 58097..59114,
        digest: "e69e17fe73297325eecd37fff53d15cfb3ca878a89317673f40dc01691dcd5b2", original: 0xe01e82169f3fc472,
        extra: false, edits: &[
            put(720, b"\x71"), put(724, b"\x80\x5f\xe1\xdf"),
        ] },
    Row { group: MissionMixups, script: 0x9e9018e1, size: 182945, function: 98117..102486,
        digest: "16f4c138128fcc7e54d98e7dc4e25689a5c3cb0010b62e1b9386edd04fc3faf4", original: 0x552aae483b4998f7,
        extra: false, edits: &[
            put(790, b"\x71"), put(2703, b"\x71"), put(3421, b"\x71"), put(794, b"\x80\x5f\xe1\xdf"),
            put(2707, b"\x80\x5f\xe1\xdf"), put(3425, b"\x80\x5f\xe1\xdf"),
        ] },
    // Omitted by Mandy. Requires explicit mission_mixups selection.
    Row { group: MissionMixups, script: 0x64bfbb28, size: 14645, function: 8663..9122,
        digest: "7f48e8b7673f97fa7a9c4e8f2c7a13da0fb4456d9beee223d92610206f443c45", original: 0x338302a4f087fc86,
        extra: true, edits: &[
            put(18, b"\x86\x34\xb9\x3e\xfd\x92\x23\xb9\x3e\xfd\x6f\x2f\x57\x14\x15\x90\x17\x94\xa7\xb6\x2c\x95\x76\x94\xa7\xb6\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08\x7a\x08"),
        ] },
    Row { group: MissionMixups, script: 0x4a01380e, size: 153144, function: 87940..88758,
        digest: "1f2f4219a0f0e1da4fd0ddadee8edf08d7d8a14592ece63857f791d91a3988a5", original: 0xdd8cd72d00a47e7d,
        extra: false, edits: &[
            put(701, b"\x31\x7c\xb6\x7b"),
        ] },
    Row { group: MissionMixups, script: 0x3401d520, size: 426790, function: 414035..415369,
        digest: "c9d766272f8ba3228d5decbb533ff13a5931eb6be1fa2adf803332d78ce79059", original: 0x473642e64dc5bfe3,
        extra: false, edits: &[
            put(1051, b"\x30\x2b\x87\xc7"),
        ] },
    Row { group: MissionMixups, script: 0x0c5eab74, size: 107161, function: 68925..69522,
        digest: "a2d2280d7d4f04cb1966fda2cbe1ebbde46825971cfe7498eac6e53c3ab24bce", original: 0x14e027dfb9ed9568,
        extra: false, edits: &[
            put(350, b"\x7c\x41\x1e\x2b"),
        ] },
    Row { group: MissionMixups, script: 0x781a4398, size: 359764, function: 67708..68349,
        digest: "9459dae049ee584e405439fa7d587bce35e4bcb1e4c0662c6db16e22afc8a0d5", original: 0xdc4628637290c586,
        extra: false, edits: &[
            put(517, b"\x8c\xf8\x14\x3f"),
        ] },
    Row { group: MissionMixups, script: 0xe0fa7f78, size: 210139, function: 110782..113821,
        digest: "5ea2b1c9ae84843fa6e24da43b2e62b0f7fe8a7ff47f29d8f8aa54d937236cfc", original: 0xe6166a895f041c72,
        extra: false, edits: &[
            put(2768, b"\x0f\x22\x6c\x88"), put(2958, b"\x2f\xc2\xd5\x15"),
        ] },
    Row { group: MissionMixups, script: 0x21e8b892, size: 104946, function: 69342..71156,
        digest: "c4ad4c6cd2d438a493d32edd7d8ec90138a184591c6404dcf3399c63f7487e0a", original: 0x599551e9c5c76265,
        extra: false, edits: &[
            put(1692, b"\x90\xaa\xbb\xf5"),
        ] },
    Row { group: MissionMixups, script: 0xc9bd000b, size: 294610, function: 146861..147529,
        digest: "69d3b6414ae49267732b8394baf4b8ebab571dddf2c7ab588022c1fb4a8a00c6", original: 0xba92646f61d9ba52,
        extra: false, edits: &[
            put(547, b"\xf4\xf0\x21\x54"),
        ] },
    Row { group: MissionMixups, script: 0xc9bd000b, size: 294610, function: 147694..148230,
        digest: "48cccb2acd8330530d215a3cd86ca803194b042816049df4947cd801f1d851ba", original: 0xde67814fe1a02b37,
        extra: false, edits: &[
            put(375, b"\x39\x09\xa2\xb8"),
        ] },
    Row { group: MissionMixups, script: 0x73e0c081, size: 2206759, function: 1238777..1248470,
        digest: "65bcab8591553d9aad14bda8e3e2c96ed5caf569f2551ab87e3ace087752ea20", original: 0xe808394f711db49d,
        extra: false, edits: &[
            put(5779, b"\x9a\xa4\x4a\xf9"),
        ] },
    Row { group: MissionMixups, script: 0x73e0c081, size: 2206759, function: 1248470..1257426,
        digest: "72df57a6622f0e33939bbf0f532889138baac17e9373580ce3c3b4a72aa5c318", original: 0xe808394f711db49d,
        extra: false, edits: &[
            put(6575, b"\x9a\xa4\x4a\xf9"),
        ] },
    Row { group: MissionMixups, script: 0x92f98e3a, size: 22330, function: 5554..6214,
        digest: "007ddbf87f5ba565de81aad27e23b910b054d74ce869887f01f8bbe33459c7b5", original: 0x57389a80942c5dd9,
        extra: false, edits: &[
            put(626, b"\xed"),
        ] },
    Row { group: MissionMixups, script: 0xefa57afc, size: 88819, function: 54226..54665,
        digest: "40682e70680e142635ab3345951d7c21b3fe2060d4933f5c5eaabb4c18072287", original: 0x8f40e487f1734780,
        extra: false, edits: &[
            put(393, b"\x7d"),
        ] },
    Row { group: MissionMixups, script: 0x713fd424, size: 89842, function: 77445..80220,
        digest: "49718996ec029eb7e5e971678ee1517591a20a7d02b628dcec4aed8d8eb4f763", original: 0x908b7dd284cff370,
        extra: false, edits: &[
            put(430, b"\x79"),
        ] },
    Row { group: MissionMixups, script: 0x21734ac6, size: 336368, function: 50710..51047,
        digest: "13fda454bfe41ccd2049fdfd326c1ef5b47e1d634e729aeed9f3bfea501f2598", original: 0x67aa24a9c7d7d06e,
        extra: false, edits: &[
            put(327, b"\xad\xbb"),
        ] },
    // minigame_controls
    Row { group: MinigameControls, script: 0xc8a2cac4, size: 691246, function: 217317..218511,
        digest: "b41db5e53285607a34811e71d34b1738c4c17d62b3bc9943f7647d1cd8b27f30", original: 0x7f822614796d1ef8,
        extra: false, edits: &[
            put(500, b"\x2d\x29\x33\x6c"),
        ] },
    Row { group: MinigameControls, script: 0xc8a2cac4, size: 691246, function: 336400..337025,
        digest: "cf06fed17126830b496c24c2dbc2085661391fd5fcba5788ee9bcd19cb11baf6", original: 0x7f822614796d1ef8,
        extra: false, edits: &[
            put(59, b"\x2d\x29\x33\x6c"),
        ] },
    // full_picks
    Row { group: FullPicks, script: 0x91b50d5d, size: 335885, function: 41873..43545,
        digest: "d4683f6de1ccbc3329a67b19dc15841c39728bfb48c836a8c0c0b543c6a532d1", original: 0x532297a342691113,
        extra: false, edits: &[
            put(179, b"\x94\x98"), put(844, b"\x94\x98"),
        ] },
    Row { group: FullPicks, script: 0x3e3771a3, size: 376138, function: 74049..75773,
        digest: "a5fe5bcaa1efba4d674f6b377e40e78178d5f654a5294bc970d1398595230903", original: 0x303abaf2e28d760d,
        extra: false, edits: &[
            put(957, b"\xd1\x1c"),
        ] },
    Row { group: FullPicks, script: 0x5424ac9d, size: 19825, function: 7618..8022,
        digest: "2a97ac219e8baf2d5df89a25cadd38366bbc8e4ad46d04c90f36bec31f911504", original: 0xf81e88fade503261,
        extra: false, edits: &[
            put(9, b"\x4b\x25"),
        ] },
    Row { group: FullPicks, script: 0x7915dfdf, size: 195132, function: 152355..167259,
        digest: "efb8c27e23d4e115a6a499ac044fd38e50feb7cfb949723d034cb25bb14d56cb", original: 0x303abaf2e28d760d,
        extra: false, edits: &[
            put(5356, b"\xd1\x1c"),
        ] },
    Row { group: FullPicks, script: 0x7f9be28b, size: 115760, function: 97722..98473,
        digest: "177000ba5f96a18df4bd0e382c3ad2606e90d12a83be47cf4a33713befcbf045", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(108, b"\x88\xa9"),
        ] },
    Row { group: FullPicks, script: 0x8035bc3a, size: 384823, function: 15245..27072,
        digest: "ed24c380b25d844bee218a3c5061823303581b00b02af09ed1769b7a00e0042f", original: 0xe1057e626f629e8d,
        extra: false, edits: &[
            put(91, b"\xc5\x2d"),
        ] },
    Row { group: FullPicks, script: 0x8035bc3a, size: 384823, function: 134004..137417,
        digest: "69e6cbe329002ccaa3b87e1af8ee4e1a9e804e9a4853eb9417fb63787849b495", original: 0x532297a342691113,
        extra: false, edits: &[
            put(451, b"\x94\x98"), put(752, b"\x94\x98"),
        ] },
    Row { group: FullPicks, script: 0xee3186af, size: 490414, function: 45291..45955,
        digest: "3beb1641a1e53e2fb824472e85a15264a6bfabf034cb9d4ef0330d0750b03b39", original: 0x303abaf2e28d760d,
        extra: false, edits: &[
            put(139, b"\xd1\x1c"),
        ] },
    Row { group: FullPicks, script: 0xee3186af, size: 490414, function: 113728..114392,
        digest: "af99be2b5e39b2d8c0327091c66ca4412b98f3b9846b30eb8c7d3878bccccb32", original: 0x303abaf2e28d760d,
        extra: false, edits: &[
            put(139, b"\xd1\x1c"),
        ] },
    Row { group: FullPicks, script: 0xba6a14dc, size: 32861, function: 10392..10564,
        digest: "1d9393dcf3ea84f62b89d6eeec6e0ce300684a1736629e24553450da695b908b", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(49, b"\x94\x98"),
        ] },
    Row { group: FullPicks, script: 0x54e02ca3, size: 248721, function: 96996..97286,
        digest: "4ef2409f29aacaf3590f3d100a43b31116144c4518e81aa39ea365abac565e74", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(58, b"\x94\x98"),
        ] },
    Row { group: FullPicks, script: 0x17ca1d94, size: 3071533, function: 2348859..2350476,
        digest: "04323cde03263928b484091f2e4a0d9165da01ed950443e4fe66bb9caaf1684a", original: 0x28c4c5a67a0806c6,
        extra: false, edits: &[
            put(555, b"\x00\x00"), put(635, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x17ca1d94, size: 3071533, function: 2489035..2489992,
        digest: "d0929d134a8892ce25db2c5a0833b3624daf2c54dddd8cad2d149d6f1cdcfcf3", original: 0x28c4c5a67a0806c6,
        extra: false, edits: &[
            put(249, b"\x00\x00"), put(646, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x0e8e47d1, size: 4507087, function: 4272157..4273500,
        digest: "136fe1b2b62274ae1f754a3751327979dff70fae2e898fa4c7d344f67ad767a9", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(422, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x0b496285, size: 269558, function: 70668..72058,
        digest: "00b2c2f579a4f5d3219fc1fc24b6003bbc43b647b61b01c41861bf5736f0144b", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(1217, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x36e7f7bd, size: 362725, function: 181717..182637,
        digest: "4ce6fd2b3957ab124fc90eac3f532b11263c0adc5f839e268c2f90ec7a5824a4", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(870, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x50d5cf7b, size: 587434, function: 124973..125554,
        digest: "cba68426d810bb6a9e475f0fadf2f295549264cffd707d9bdb0b541e11ae1b4b", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(437, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x530a87aa, size: 586151, function: 524768..525792,
        digest: "5d3438d8730673b6029fb9dcc97a15790c5758fa8d97498cdd2116b275e37189", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(940, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x5cbda7ae, size: 152835, function: 104289..107815,
        digest: "ecee669d4710c3e9f185492535a803b88f3fe73670564ef5ab321d205966a6e3", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(585, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x66ed5774, size: 414940, function: 14905..15635,
        digest: "b27e2bc11d74a86616471f5e11bd0364e6b64c2e47155d2de2125c2657fd3923", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(483, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x71bd9cf7, size: 499925, function: 22669..23261,
        digest: "49ae24d709eb73562a5df37448efc90a964ee0f830e7dd8a8d49c36ff426d687", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(155, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x71bd9cf7, size: 499925, function: 150793..153872,
        digest: "397ec122d48a4ad6982175a30e0e04332122fc284629b08052f5806b411ccaa6", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(2368, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x87478ab6, size: 399589, function: 213880..214160,
        digest: "a4670ba8e6216407d3ff2e334229793eca352717a4187f211d4bea725feefdbd", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(140, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x87478ab6, size: 399589, function: 214296..214366,
        digest: "344ca08dae6fcfc59324a10ed6a79108ee74805ebb04e7913b0b937dc3afe684", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(14, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0x99a94129, size: 780424, function: 441707..443485,
        digest: "b1ae16a45befd8e97a49281c7437da86650ff415921d3de597b760190e302868", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(1609, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xa38f3719, size: 638284, function: 65666..66124,
        digest: "faaeea2c8477852dfa2de9daff7baea192a31bd9b2cd00e025b5115770727eac", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(368, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xb87825f4, size: 381901, function: 103431..104071,
        digest: "7df19e5ba8d08d5659518ec095ae5bf59e2649acc507e1d080bb51d93ae43499", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(583, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xb87825f4, size: 381901, function: 114952..115325,
        digest: "776bb245736ee3f7f10c6d34828115e1adcf19b2be009b05b17d39a64e14200e", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(308, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xb87825f4, size: 381901, function: 115325..116634,
        digest: "01f03fa875a256c11884f71dc13a673ad6aae5262a5695088ac35dff0bb2c762", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(1244, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xb87825f4, size: 381901, function: 116634..118305,
        digest: "03ea4f2cf4887cdb51bd5f77fdc4c9bb873195488938a1036273d4917fb66d0c", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(1600, b"\x00\x00"),
        ] },
    Row { group: FullPicks, script: 0xe4553628, size: 73444, function: 26961..27512,
        digest: "6d52cb556a3c79da8368fafc4f5465cf8c307a75176355c6f8968d08bb91ffb5", original: 0x953acb7c1c5dc1e9,
        extra: false, edits: &[
            put(492, b"\x00\x00"),
        ] },
    // mission_mixups
    Row { group: MissionMixups, script: 0x91aeeebb, size: 339119, function: 281226..288282,
        digest: "7f9d852f586cd062b48d189f9e4ac47b35fe23643932f121530b885d25f55ee0", original: 0xfa7fc26aeaa440ce,
        extra: false, edits: &[
            put(6962, b"\x87\xf6"),
        ] },
    // stuck_moments
    Row { group: StuckMoments, script: 0xcf4876ea, size: 449215, function: 344972..347860,
        digest: "ee74f3b72cc5ebd5332c66bba83364fc4022b771cec91f64c468cd2be36c4b5d", original: 0x45cc91e789a92257,
        extra: false, edits: &[
            put(861, b"\x1a\x90"),
        ] },
    Row { group: StuckMoments, script: 0x0e8e47d1, size: 4507087, function: 256189..256431,
        digest: "86386647681cf52a5bed76baf26ba8a45c8a44f7cdb73720e8120927b051f4e0", original: 0x45cc91e789a92257,
        extra: false, edits: &[
            put(68, b"\x1a\x90"),
        ] },
    // sleep_scene
    Row { group: SleepScene, script: 0x08d17348, size: 10298695, function: 5203499..5204424,
        digest: "bf6fb061b43469c22f42cbc90e0f1675a38c612e8841625cf0c4f4ebae1676fe", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(297, b"\x57\x14"),
        ] },
    // soft_triggers
    Row { group: SoftTriggers, script: 0x3b13d5cd, size: 163466, function: 54135..54429,
        digest: "37fa297c7b06cca2fdac6134458543135aa9015b33084d6b8adb64ea316a8bb2", original: 0x61bd7f94a915bacc,
        extra: false, edits: &[
            put(49, b"\x72"),
            put(86, b"\x2c\x95\x16\x94\xa7\xb6\x19\xb7\xf6\xc2\xbb\xaa\x19\x6d\x9b\x87\xad\x94\xa7\xb6\x19\xb7\x8d\xe6\x27\x58\x53\x8d\xe6"),
        ] },
    // hideout_remark
    Row { group: HideoutRemark, script: 0x719ec040, size: 19095, function: 14292..18591,
        digest: "0f980f0d055cb2cf7892baf5b87f8f03a7e92ef23705446025eed519bc6ed901", original: 0xfe1c108a327d7fa2,
        extra: false, edits: &[
            put(1901, b"\x57\x14"),
        ] },
    // middle_lift
    Row { group: MiddleLift, script: 0x9e9018e1, size: 182945, function: 98117..102486,
        digest: "16f4c138128fcc7e54d98e7dc4e25689a5c3cb0010b62e1b9386edd04fc3faf4", original: 0xe01e82169f3fc472,
        extra: false, edits: &[
            put(2373, b"\x71"), put(2377, b"\x80\x5f\xe1\xdf"),
        ] },
    // third_mood
    Row { group: ThirdMood, script: 0x0e8e47d1, size: 4507087, function: 488518..488883,
        digest: "627f7c5ccde08c2fb17e51325d05adb99db8312e52639999b6c31d686382ae27", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(291, b"\x94\x98"),
        ] },
    // water_level
    Row { group: WaterLevel, script: 0x17ca1d94, size: 3071533, function: 843316..843493,
        digest: "72c8c33b15037352b4b46e274843b90985fce6bf06a2da80f3c47b1bcbdb4fd1", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(53, b"\x94\x98"),
        ] },
    // moved_furniture
    Row { group: MovedFurniture, script: 0xe01162b1, size: 120026, function: 77257..81622,
        digest: "9912f59aa43acb53b01de07847c1043c4faec7ab8ab834b83314eb96bb73450c", original: 0x9f5b09a49c4de031,
        extra: false, edits: &[
            put(3526, b"\x93\x9f\xe6\x22"), put(4086, b"\x93\x9f\xe6\x22"),
        ] },
    // tv_call
    Row { group: TvCall, script: 0x08d17348, size: 10298695, function: 9998070..9998178,
        digest: "eee3f6aab39dae7694bbec423502b1392856b8ebe1256a495528c044a44ce23b", original: 0x41d8c327f1cd1229,
        extra: false, edits: &[
            put(8, b"\x51\x3b\x30"),
        ] },
    // wanted_limit
    Row { group: WantedLimit, script: 0x0b496285, size: 269558, function: 102733..102941,
        digest: "2d75e164719793be8583a836becafda73e78280206cde10d8f93af020eef3ced", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(17, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x0b496285, size: 269558, function: 114652..115162,
        digest: "522f0417006fcdede919b3bf1e7363fc318d05400c995194a3dcdb3962da7ae3", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(20, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x0b496285, size: 269558, function: 205996..208349,
        digest: "0edc45242de7c1b3643da0b2e8e328ec2bb8b3501912ea86df1b145829a6a667", original: 0x703c974dfb6b92f6,
        extra: false, edits: &[
            put(749, b"\x0e\xa1"), put(1547, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x0b496285, size: 269558, function: 208349..208772,
        digest: "2e2c79dcbb7ddfe64df4f5f9d37309cae137362d87e9b76b84c71a711556ddf5", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(138, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x0b496285, size: 269558, function: 219497..222862,
        digest: "2cadf8630a1a930be231167f2fa7ef4181f1c3e4b44fbf41777db35ab300aca5", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(863, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xedfb7f73, size: 327182, function: 7715..8021,
        digest: "ceac984d6e62b3713a5dc0ff7d9fd2b853c8004c1ac17bfbe5b00ac14e7396fd", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(24, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xedfb7f73, size: 327182, function: 221013..223097,
        digest: "a4e2e93a7fe512887d7cea114f23d3faebe46c86a4af0cc617c0cfd755c41e0d", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(1154, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xedfb7f73, size: 327182, function: 284168..286821,
        digest: "1d8b345162a3f8b06d6ef5e5f8d3531226527c80530c82b5d10ecd0c647e8bd8", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(1043, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xedfb7f73, size: 327182, function: 312918..316422,
        digest: "f5289853b121ec8c695a375d232f133e745aca6ff4fb638466057cc221a150e1", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(2031, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x713fd424, size: 89842, function: 56036..56849,
        digest: "760eb4ee8c2fee33d3ee84562ee3c80cb7b3a1d122f2c066a570b9309f6078d3", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(54, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x4fa9b1f3, size: 209666, function: 5658..5985,
        digest: "1f85f0896a87c043d5b9e9ea6c8269e764cd05e98942e280db16dc2b131a74a9", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(3, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x4fa9b1f3, size: 209666, function: 202929..206689,
        digest: "bb37d180263ce336df9de12ea53723c98810bfc2c8edde87c676ddc73c73a7c9", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(383, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xb5ddd565, size: 348978, function: 243046..244757,
        digest: "cbc73fa6ddefdbfb47c2af054b9a87848441ae5d8c6a2eff0e97aac857471eec", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(1051, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x99a94129, size: 780424, function: 673921..677310,
        digest: "2de1b822bee519f321f11a3944264c0be91c298c4968f4837479ce4a54451078", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(2014, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0xcf622c02, size: 175527, function: 123163..123455,
        digest: "611c28f8a7d141ee154aa1f9152d9d472a67f9d62fefd6ba840583099ce2d49f", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(27, b"\x0e\xa1"),
        ] },
    Row { group: WantedLimit, script: 0x974213cc, size: 669879, function: 425564..427463,
        digest: "2c4ae37f1db455c065bdaa36f540f38fb2ad81ecd7c61674521a9b247b9a169c", original: 0x21a9f756505c37ae,
        extra: false, edits: &[
            put(76, b"\x0e\xa1"),
        ] },
    // hideout_talks
    Row { group: HideoutTalks, script: 0x719ec040, size: 19095, function: 14292..18591,
        digest: "0f980f0d055cb2cf7892baf5b87f8f03a7e92ef23705446025eed519bc6ed901", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(618, b"\x1a\x90"),
        ] },
    Row { group: HideoutTalks, script: 0x83ed64dd, size: 18160, function: 13341..17576,
        digest: "f84b525381c2285baffd09596547577dd84a65a3aed2936ff66fd60fd51c071d", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(617, b"\x1a\x90"),
        ] },
    Row { group: HideoutTalks, script: 0x217ef147, size: 18245, function: 12286..16616,
        digest: "b18f01cf2312143be753e771541df99663b0a5b7d03991141ea3ffbb53916965", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(707, b"\x1a\x90"),
        ] },
    Row { group: HideoutTalks, script: 0xac68011a, size: 18300, function: 14323..18300,
        digest: "f9acf3861dbfff27b32b2a17287e61a5d32270120b856e210031099a2dd47afa", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(542, b"\x1a\x90"),
        ] },
    Row { group: HideoutTalks, script: 0xf0399f7a, size: 15593, function: 9788..14163,
        digest: "cca0f4ec9f19d7387fe5167c340fbc53f7598859c82123e9f56861e6dc880a20", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(383, b"\x1a\x90"),
        ] },
    Row { group: HideoutTalks, script: 0xfd270058, size: 10925, function: 6897..10925,
        digest: "84a467a1af24a3e512e4f6cb4d80af0247d51e779c9cf6712425b4b77fde8c40", original: 0x643ebfbf8be7c640,
        extra: false, edits: &[
            put(303, b"\x1a\x90"),
        ] },
    // second_group
    Row { group: SecondGroup, script: 0x83742d90, size: 360666, function: 65248..65506,
        digest: "60c744195c7186a90a4fca8097a5af053fa40756f7b2bb6deae55b4df5e51524", original: 0xff343326be819b35,
        extra: false, edits: &[
            put(160, b"\x2d"),
        ] },
    // own_dispute
    Row { group: OwnDispute, script: 0x33cd097c, size: 555973, function: 162762..163641,
        digest: "ff36ab6e96d18e2fea96fcd34da2a8c0f93e9deb5ffc1993609fa05c4a6ff8c5", original: 0x47b1cc0b9d35cb4d,
        extra: false, edits: &[
            put(844, b"\x11\x5e"),
        ] },
    Row { group: OwnDispute, script: 0x33cd097c, size: 555973, function: 164773..165615,
        digest: "fbeeaad6b41c3a1cb152ffe4f77080baa61a743cfe58449b190da3a48775e9a5", original: 0x61c3dd8f3cdb03f0,
        extra: false, edits: &[
            put(807, b"\xc1"),
        ] },
    // script_time
    Row { group: ScriptTime, script: 0xcf4876ea, size: 449215, function: 247069..249003,
        digest: "bab68eb0c22a6942ea1b949ede7892dcd9dc862675ed827ced992fccc0f8df8c", original: 0x22f2e74ad435cfd0,
        extra: false, edits: &[
            load(1557, b"\xe8\x5e\x85", 0),
        ] },
    Row { group: ScriptTime, script: 0xab0000a4, size: 48617, function: 36159..42875,
        digest: "69421e51eb9d199f8d1d1ce8a6a563b808e6493d6006a81d0ae584d1fa43b2fb", original: 0xc157916ed6cb722e,
        extra: false, edits: &[
            load(1453, b"\xe8\x5e\xe0", 1), load(1473, b"\xe8\x5e\xe0", 1),
        ] },
    Row { group: ScriptTime, script: 0x4dfbab10, size: 30918, function: 8551..10159,
        digest: "d728fc6f4b29a4e82427efc27e1d8e9cbdbe334bbebd42334981b3334fbfea84", original: 0x5f62ec899c3a8d78,
        extra: false, edits: &[
            load(1482, b"\xe8\x5e\x4f", 2),
        ] },
    Row { group: ScriptTime, script: 0x974213cc, size: 669879, function: 484..1924,
        digest: "f7c8b4ab456f1591ec8fc22804eb47610ead73e178c840cd7b2afdd877014bc8", original: 0xd805c8213d7bc03b,
        extra: false, edits: &[
            load(513, b"\xef\x4d\xaa\x94\xa7\xb6", 3), load(685, b"\xef\x4d\x11\x94\xa7\xb6", 4),
            load(857, b"\xef\x4d\x7c\x94\xa7\xb6", 5), load(1029, b"\xef\x4d\xdb\x94\xa7\xb6", 6),
            load(1201, b"\xef\x4d\x46\x94\xa7\xb6", 7), load(1370, b"\xef\x4d\xad\x94\xa7\xb6", 8),
        ] },
    Row { group: ScriptTime, script: 0x704bf457, size: 48297, function: 41106..42405,
        digest: "3caf42ab0f09e48bb77c0c975f9d04dde0f9a36afc61f136283abf46903612e2", original: 0xf034f8eec6cbdd67,
        extra: false, edits: &[
            load(987, b"\xe8\x5e\x39", 12), load(998, b"\xe8\x5e\xa4", 13),
            load(1009, b"\xef\x4d\x03\x94\xa7\xb6", 14), load(1264, b"\xef\x4d\x6e\x94\xa7\xb6", 15),
        ] },
    Row { group: ScriptTime, script: 0xc7f64ce1, size: 90460, function: 68231..72477,
        digest: "264f700a195761edd13c15ba11374a78a0e716f8f223e1b3d31871a987031d4b", original: 0x1282262c9b2c551c,
        extra: false, edits: &[
            load(2189, b"\xef\x4d\xd5\x94\xa7\xb6", 16),
        ] },
    Row { group: ScriptTime, script: 0x17ca1d94, size: 3071533, function: 1781906..1782237,
        digest: "174c7c637a4502384da0d1168a3e3b7ad1a8192ee1e8b7a8287f460ad4e5d027", original: 0x11b36368cd7d64c1,
        extra: false, edits: &[
            load(129, b"\xe8\x5e\x30", 17),
        ] },
    Row { group: ScriptTime, script: 0x17ca1d94, size: 3071533, function: 2425914..2426610,
        digest: "a60883e8a513f1929add0e4eb8e6e418c6c9f22b4891d39ca3867ceb98fe75e6", original: 0x11b36368cd7d64c1,
        extra: false, edits: &[
            load(129, b"\xe8\x5e\x30", 17),
        ] },
    Row { group: ScriptTime, script: 0xee3186af, size: 490414, function: 132501..133251,
        digest: "178df3e7c36a758c107de7a0dd1652ecb5a6d1bec79d953555dfbbec6b8a38eb", original: 0x5f62ec899c3a8d78,
        extra: false, edits: &[
            load(623, b"\xe8\x5e\x4f", 2),
        ] },
    Row { group: ScriptTime, script: 0x238addf2, size: 49113, function: 35746..36489,
        digest: "89384782fd0486857a6eb3cf308b5cf5edd3be525bc5c14f0d4b0b46770b39bf", original: 0x5256f65b873c6360,
        extra: false, edits: &[
            load(691, b"\xe8\x5e\xcc", 21),
        ] },
    Row { group: ScriptTime, script: 0xae520239, size: 96175, function: 87328..87558,
        digest: "92cc739f8807eec649431553372329064de49c4e98dfd876ceecd91f324acfd3", original: 0x9fbe87da5ac654ca,
        extra: false, edits: &[
            load(160, b"\xe8\x5e\x2b", 22),
        ] },
    Row { group: ScriptTime, script: 0x6c653e50, size: 803698, function: 647355..647505,
        digest: "1cbeb1dd0c14d0b64359561e1f76db75528a2d76c1c3f7acb059d734b2e2bf08", original: 0xbdadd39ee0061fba,
        extra: false, edits: &[
            load(38, b"\xe8\x5e\x85", 0), load(60, b"\xe8\x5e\x85", 0),
        ] },
    Row { group: ScriptTime, script: 0x359b4f78, size: 406401, function: 274474..274771,
        digest: "15f1c087ab8554b9245ae5c04a05c1d0fc7b45fe6f9f11f32156b8d46b48ebd3", original: 0x9fbe87da5ac654ca,
        extra: false, edits: &[
            load(228, b"\xe8\x5e\x96", 23),
        ] },
    Row { group: ScriptTime, script: 0x359b4f78, size: 406401, function: 400055..402369,
        digest: "e8e98c25de70cbe6cc1623fc1b8740c737310e3f661708970c3fd98f5371c68d", original: 0x0027ca26b7ed7c55,
        extra: false, edits: &[
            load(1149, b"\xe8\x5e\xfd", 24), load(1242, b"\xe8\x5e\x58", 25),
        ] },
    Row { group: ScriptTime, script: 0x0fd9b621, size: 36207, function: 22432..23247,
        digest: "8e1fec9ec92d42fbd941bfca1d8dc108682dc95cad9b666a3d60d48fd6e70053", original: 0xc6fe8e1ca7e033b0,
        extra: false, edits: &[
            load(185, b"\xef\x4d\xc7\x94\xa7\xb6", 26),
        ] },
    Row { group: ScriptTime, script: 0x0fd9b621, size: 36207, function: 23247..23998,
        digest: "63d406316f4824b1c59f48c247134ee3e7d863300b4a08e70478411ad8a4c43d", original: 0xc6fe8e1ca7e033b0,
        extra: false, edits: &[
            load(185, b"\xef\x4d\xc7\x94\xa7\xb6", 26),
        ] },
    Row { group: ScriptTime, script: 0xcf4876ea, size: 449215, function: 178046..178748,
        digest: "09ed53f526e03f6e8dd7903aaec249088a54f81dda70e983f49467c0cadd24f7", original: 0xd80c368f5b4b3cad,
        extra: false, edits: &[
            load(440, b"\xef\x4d\x22\x94\xa7\xb6", 27),
        ] },
    Row { group: ScriptTime, script: 0x73e0c081, size: 2206759, function: 458459..461714,
        digest: "94f0860fb50bab24b320df533197ace2abd539553b60030672afa37e1c5f4c57", original: 0xd207ed9800154e42,
        extra: false, edits: &[
            load(2765, b"\xef\x4d\x89\x94\xa7\xb6", 28),
        ] },
    Row { group: ScriptTime, script: 0x73e0c081, size: 2206759, function: 412905..413549,
        digest: "40fb893fcfa342ea32192a5fcb99d5263d659f29014497eef32b353625976717", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(612, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0x73e0c081, size: 2206759, function: 413549..413938,
        digest: "4a028e4c57fb6a89f16a4cdfcceda2df25c363892527e56942a41918554a29ad", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(357, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0x7937ee84, size: 809342, function: 193319..193690,
        digest: "bdbf8121c7399371e2a4e4b10ace3757ade6f7db90b829da0914fba776655082", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(332, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0x7937ee84, size: 809342, function: 196691..197457,
        digest: "65ca42fec90e5554d5777bf9240738759090a83c3cbc61df4bc0ab7602742a6b", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(727, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0x7937ee84, size: 809342, function: 197457..197850,
        digest: "502ed77bfc67169ba0019b8a3129a9a4064af9dde357c09b627f70389f43333a", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(361, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xe991e78d, size: 444732, function: 130253..131333,
        digest: "eb9bff8bd7e6cf0b62386e13720631c692220a1ebb9d8d63de357bd40ada7310", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(388, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xe991e78d, size: 444732, function: 278625..280122,
        digest: "347f1bc1fb030fdfd6aff98fe996637dced732eae35ff9ba133e886c4bb5cfb6", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(805, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xe991e78d, size: 444732, function: 327874..328231,
        digest: "851e09ea62e3099cb625c84f31094c9f12314eae3a2bd78126dd0cc3388491a7", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(325, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xe991e78d, size: 444732, function: 328231..328617,
        digest: "5c1ac70b183017c65b226c2c88279e860cdcc0ecafa66cc6eb010c8c0e9c0180", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(354, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xb4a14a2f, size: 339698, function: 33878..34929,
        digest: "fd6a0aceb526c5320f93eb36550c8607b999d4314b356a6dccf8229cd4b1650a", original: 0xaf59abe1a638e6eb,
        extra: false, edits: &[
            load(546, b"\xef\x4d\x89\x94\xa7\xb6", 28), load(730, b"\xef\x4d\x53\x94\xa7\xb6", 30),
            load(756, b"\xef\x4d\xbe\x94\xa7\xb6", 31),
        ] },
    Row { group: ScriptTime, script: 0xb4a14a2f, size: 339698, function: 50816..51882,
        digest: "a829d01ca1e5b6e4d2643f8e7041273eff8455a6b80fb5d5f17e1cf40e144789", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(1018, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xb4a14a2f, size: 339698, function: 212954..213456,
        digest: "9dbe45cb33a786432e81f007dfc5b9e3d8e0c7b418e4030a28ae30871e0f37b1", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(463, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xfedf9406, size: 231593, function: 14568..16388,
        digest: "e7c2f9a7b6cdd4e64f7bedfb05eb3783ebaca4b015c3273daf3fdddd868a5886", original: 0xf91aded593390d56,
        extra: false, edits: &[
            load(582, b"\xef\x4d\x25\x94\xa7\xb6", 32), load(745, b"\xef\x4d\x80\x94\xa7\xb6", 33),
            load(848, b"\xef\x4d\x80\x94\xa7\xb6", 33), load(1520, b"\xef\x4d\x80\x94\xa7\xb6", 33),
            load(1620, b"\xef\x4d\x80\x94\xa7\xb6", 33), load(1658, b"\xef\x4d\xc7\x94\xa7\xb6", 26),
            load(1696, b"\xef\x4d\xef\x94\xa7\xb6", 34), load(1790, b"\xef\x4d\x25\x94\xa7\xb6", 32),
        ] },
    Row { group: ScriptTime, script: 0xfedf9406, size: 231593, function: 190436..195021,
        digest: "25bf6cee74457253279f7ef4e624895fec569611bbc73b9b8c9d516f14f0188f", original: 0x25ce70694fc1332b,
        extra: false, edits: &[
            load(1742, b"\xef\x4d\x25\x94\xa7\xb6", 32), load(1767, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: ScriptTime, script: 0xd8fde5e2, size: 390094, function: 102111..104228,
        digest: "78108f1f75c08dfd64aa44124534dc87e5d33731dbcd7c5466cdcb4a5e048e70", original: 0x9d68fea0ae2e934d,
        extra: false, edits: &[
            load(1920, b"\xef\x4d\x4a\x94\xa7\xb6", 35),
        ] },
    Row { group: ScriptTime, script: 0xd8fde5e2, size: 390094, function: 200769..202161,
        digest: "f4213e075795d68c526fa53b6a292934f9c82aca05bf33c6b1ae2a11d856c2fc", original: 0x7d0e58bc8f59220a,
        extra: false, edits: &[
            load(982, b"\xef\x4d\x4a\x94\xa7\xb6", 35), load(1136, b"\xef\x4d\x4a\x94\xa7\xb6", 35),
            load(1258, b"\xef\x4d\x4a\x94\xa7\xb6", 35),
        ] },
    Row { group: ScriptTime, script: 0xd8fde5e2, size: 390094, function: 316887..318292,
        digest: "139f9cd4fa81869537d8e1df8f9ee668ac0819b5f1382884941a91700e7ad338", original: 0x904927c28c336cc6,
        extra: false, edits: &[
            load(1228, b"\xef\x4d\xb1\x94\xa7\xb6", 36),
        ] },
    Row { group: ScriptTime, script: 0xd5eff4b9, size: 41548, function: 15624..15970,
        digest: "37d8e05c5cf0f0bfe7dc4f9d223f2f2f890cffe82cafcdf2258bc4ec216c454b", original: 0xc5341f33a4396d80,
        extra: false, edits: &[
            load(321, b"\xef\x4d\x25\x94\xa7\xb6", 32),
        ] },
    Row { group: ScriptTime, script: 0xd5eff4b9, size: 41548, function: 15970..16230,
        digest: "d6973508a9065bfe11e00d7d9af040af0be89a99b9cfec65eac91ebd739cb96a", original: 0xc5341f33a4396d80,
        extra: false, edits: &[
            load(238, b"\xef\x4d\x25\x94\xa7\xb6", 32),
        ] },
    Row { group: ScriptTime, script: 0x232799fc, size: 105385, function: 1450..1633,
        digest: "f6792b0ed3102d511f536b96f80d1af9c222ba4b95aac88fec656638f696c47e", original: 0x28be0c049f11f7fe,
        extra: false, edits: &[
            load(44, b"\xef\x4d\x1c\x94\xa7\xb6", 37), load(96, b"\xef\x4d\x1c\x94\xa7\xb6", 37),
        ] },
    Row { group: ScriptTime, script: 0x0b496285, size: 269558, function: 209794..214774,
        digest: "4f13b19979b17ed36a81ee54bc98e54df01a3e729b65d44b277efa5ecd055407", original: 0x9000ace141749c9e,
        extra: false, edits: &[
            load(2536, b"\xef\x4d\x7b\x94\xa7\xb6", 38), load(2558, b"\xef\x4d\x7b\x94\xa7\xb6", 38),
        ] },
    Row { group: ScriptTime, script: 0x22b017c9, size: 221046, function: 129726..132522,
        digest: "e1b86d8a1c75887babb678f1fa39bc1294123275b62d44e37f51b84afd5ef6d5", original: 0x9d68fea0ae2e934d,
        extra: false, edits: &[
            load(2241, b"\xef\x4d\x4a\x94\xa7\xb6", 35),
        ] },
    Row { group: ScriptTime, script: 0xd8ead8ed, size: 122538, function: 38406..39060,
        digest: "937e9271e746ce528a0dd13bb350bd7fff6cf5ee5de12ecd98840103b43dcdcd", original: 0xf01d0c32870d1057,
        extra: false, edits: &[
            load(180, b"\xef\x4d\x4d\x94\xa7\xb6", 40), load(325, b"\xef\x4d\x4d\x94\xa7\xb6", 40),
            load(568, b"\xef\x4d\x4d\x94\xa7\xb6", 40),
        ] },
    Row { group: ScriptTime, script: 0xd8ead8ed, size: 122538, function: 62625..62886,
        digest: "4211ba85a3ea5cb958b48781799c9f9707f182d2d21b02e14a7c200cce7ba6fc", original: 0x9d68fea0ae2e934d,
        extra: false, edits: &[
            load(120, b"\xef\x4d\xe6\x94\xa7\xb6", 39),
        ] },
    // unsure_timing
    Row { group: UnsureTiming, script: 0xab0000a4, size: 48617, function: 11878..12045,
        digest: "e46d67784cb63d27ac85b19034b41c16c3118bbdb102e2b012abf825313199ee", original: 0xc157916ed6cb722e,
        extra: false, edits: &[
            load(57, b"\xe8\x5e\xe0", 1), load(77, b"\xe8\x5e\xe0", 1),
        ] },
    Row { group: UnsureTiming, script: 0xab0000a4, size: 48617, function: 44965..45732,
        digest: "7cd78b5350c045b817db1d302fa186e83a486a6b55a0b8d20aaa77670f436071", original: 0xc157916ed6cb722e,
        extra: false, edits: &[
            load(117, b"\xe8\x5e\xe0", 1), load(140, b"\xe8\x5e\xe0", 1),
        ] },
    Row { group: UnsureTiming, script: 0x0e8e47d1, size: 4507087, function: 256189..256431,
        digest: "86386647681cf52a5bed76baf26ba8a45c8a44f7cdb73720e8120927b051f4e0", original: 0xe6a96d7f100b2821,
        extra: false, edits: &[
            load(46, b"\xe8\x5e\x08", 9),
        ] },
    Row { group: UnsureTiming, script: 0x0c55e763, size: 29362, function: 5490..6048,
        digest: "f5cd2a7cdcd39c3dcd896efa95a5ab6c318ae7d7501375c5d4f1ad1ed90663f5", original: 0x26bc127e6e3cffd0,
        extra: false, edits: &[
            load(78, b"\xe8\x5e\x77", 10), load(511, b"\xe8\x5e\xd2", 11),
        ] },
    Row { group: UnsureTiming, script: 0x0c55e763, size: 29362, function: 4105..5490,
        digest: "410140a54fbcf3c7ede495edbb6b5d04efaad67aa307bfb6fcb84bbcf60806d4", original: 0x22f2e74ad435cfd0,
        extra: false, edits: &[
            load(429, b"\xe8\x5e\x85", 0),
        ] },
    Row { group: UnsureTiming, script: 0x91b50d5d, size: 335885, function: 232538..235380,
        digest: "32368f0a7c810a7c30726c96ebd32687cb205e0c4bc47e33a9659590764a3515", original: 0xa9fba6304d7b8cd8,
        extra: false, edits: &[
            load(333, b"\xe8\x5e\x9f", 18),
        ] },
    Row { group: UnsureTiming, script: 0x8e304ce4, size: 73518, function: 67824..69943,
        digest: "623c96256e4cc302f42570ebb78284ecf6a65dd19b18c0592298f223ee7b5951", original: 0x7e5a811b5241b544,
        extra: false, edits: &[
            load(1449, b"\xe8\x5e\xfa", 19),
        ] },
    Row { group: UnsureTiming, script: 0xa29b7e66, size: 140031, function: 35871..36436,
        digest: "da35a8561faf36ca83dc3ef941d09404eb347c26534ae6074bf5b0c4a426becf", original: 0x1ed2834a908c03ec,
        extra: false, edits: &[
            load(353, b"\xe8\x5e\x61", 20),
        ] },
    Row { group: UnsureTiming, script: 0x73e0c081, size: 2206759, function: 412339..412905,
        digest: "52b4b13cdef5e4ae565939592a4bf4040591b640bffee2bfcec6e52318db2d66", original: 0x847bad795578fa39,
        extra: false, edits: &[
            load(534, b"\xef\x4d\xf4\x94\xa7\xb6", 29),
        ] },
    Row { group: UnsureTiming, script: 0xa21d5243, size: 502927, function: 209595..210099,
        digest: "0a71095fc0929e4e6a62b53edc36f5a03f086a186bc7fe084d98e77c6e808d76", original: 0x9d68fea0ae2e934d,
        extra: false, edits: &[
            load(14, b"\xef\x4d\x4a\x94\xa7\xb6", 35),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 2029889..2030723,
        digest: "33b55402771b7ef0b44ffa9112d3f879f697a7879528def245e2a206ff66fb6f", original: 0xc5341f33a4396d80,
        extra: false, edits: &[
            load(237, b"\xef\x4d\x25\x94\xa7\xb6", 32),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 593616..594346,
        digest: "0f9d5ca34c62fa8dce89975e7b06257c50a67d8aa2e93c6c229789588d20b35c", original: 0xb1d6742cd047479c,
        extra: false, edits: &[
            load(581, b"\xef\x4d\xa8\x94\xa7\xb6", 41),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 594346..595145,
        digest: "6ab29eaf02b2febd575eaaac861b9621a2b7d5f8e0d912c797e9be1de8bfa3be", original: 0x904927c28c336cc6,
        extra: false, edits: &[
            load(655, b"\xef\x4d\xb1\x94\xa7\xb6", 36),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 594346..595145,
        digest: "6ab29eaf02b2febd575eaaac861b9621a2b7d5f8e0d912c797e9be1de8bfa3be", original: 0x8827f106b2750430,
        extra: false, edits: &[
            load(125, b"\xef\x4d\x7b\x94\xa7\xb6", 38),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 1199470..1200488,
        digest: "e115ed13448438c08c70843192ceecf3074cef85150d143ed63b7f7ffd30c1c2", original: 0x4f1b130549f467ed,
        extra: false, edits: &[
            load(404, b"\xef\x4d\x17\x94\xa7\xb6", 42),
        ] },
    Row { group: UnsureTiming, script: 0x2fc90815, size: 569020, function: 169807..170595,
        digest: "311ce677ed1a7ac1793fc42e1fd45032abae8a9632eee0f95f4df83d5e5e1d1c", original: 0x94b1723ea669c126,
        extra: false, edits: &[
            load(12, b"\xef\x4d\x72\x94\xa7\xb6", 43), load(54, b"\xef\x4d\x72\x94\xa7\xb6", 43),
            load(96, b"\xef\x4d\x72\x94\xa7\xb6", 43),
        ] },
    Row { group: UnsureTiming, script: 0x9edaab12, size: 2350285, function: 1196967..1197211,
        digest: "65de7f2c284ad7d01828c889f39e852abd005663b87a05affcae95b73b56bf28", original: 0x6a16f07b1e3e629c,
        extra: false, edits: &[
            put(13, b"\x7a\x08\x7a"),
            put(17, b"\xfb\x3c\x61\xf1\xb7\x8c\x7a\x08\xfb\x3c\x11\xf1\x19\xb7\x4a\x89\x4a\x89\x00\x3d\xe4\x37\x61\xf1\xb7\x8c\x64\x19\xa0\x87\x4f\xf6\xc2\x47\xc9\x7a\x6d\x9b\x87\x77\x94\xa7\xb6\x93\xbf\x70\x08\x32\x6e\x7a\x08\x7a\x08\xfb\x3c\x11\xf1\x93\xbf\x19\xb7\x4a\x89\xf6\xc2\x85\x94\x17\x13\x4a\x89"),
        ] },
    // tiring_prompt
    Row { group: TiringPrompt, script: 0xd8ead8ed, size: 122538, function: 38406..39060,
        digest: "937e9271e746ce528a0dd13bb350bd7fff6cf5ee5de12ecd98840103b43dcdcd", original: 0xab53837525595c67,
        extra: false, edits: &[
            put(69, b"\x03"), put(387, b"\x7a\x08"), load(389, b"\xef\x4d\xe6\x94\xa7\xb6", 39),
            put(395, b"\xe4\x37\x51\xbb\x50\x62\x50\x62"), put(604, b"\x2c\x95\x2c\xa2\x3c\x2d\x50\x62"),
        ] },
];
