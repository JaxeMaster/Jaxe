//! Per-build addresses in known title builds.
//!
//! Only per-build offsets live here (nothing of the title
//! itself). Every lookup checks the build's hash first.

/// First 16 hex digits of the BLAKE3 of the Series X 1.0.2.1 executable.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// The watchdog's heartbeat (title+0x71b6338): a time three of the title's
/// functions store there as it advances. The watchdog thread looks at it
/// once a second and ends the process when it has not changed for 30 looks
/// in a row, or when a section the title marked as GPU work has been open
/// for 300 s (the loop's first form only). The handler it calls decodes
/// "GPU Loc Sig" and writes 0x4d8bd421 to address 0: the kill the crash
/// reports show. Only the watchdog reads the heartbeat, and only to see
/// whether it changed, so a value written to it from outside counts as
/// the title advancing.
const HEARTBEAT: usize = 0x71b6338;

/// The address of the title's watchdog heartbeat ([`HEARTBEAT`]) in the
/// image at `base` whose original BLAKE3 is `hash`; `None` for another build.
pub fn watchdog_heartbeat(base: usize, hash: &blake3::Hash) -> Option<usize> {
    hash.to_hex()
        .starts_with(BUILD_1_0_2_1)
        .then_some(base + HEARTBEAT)
}

/// Runtime functions whose code and unwind layout have been checked for
/// whole-instruction AVX-only translation.
pub(crate) fn legacy_functions(hash: &blake3::Hash) -> bool {
    hash.to_hex().starts_with(BUILD_1_0_2_1)
}

/// Only these functions allow a short operation to share the next
/// instruction. Other functions retain every original instruction boundary.
pub(crate) fn legacy_pairs(hash: &blake3::Hash, range: std::ops::Range<u32>) -> bool {
    legacy_functions(hash)
        && matches!(
            (range.start, range.end),
            (0x2157654, 0x21583b8) | (0x69d80, 0x6a0ba)
        )
}

/// Short count and vector instructions with independently checked
/// successor boundaries. No indirect entries into the pairs.
pub(crate) fn loading_pairs(hash: &blake3::Hash, range: std::ops::Range<u32>) -> bool {
    legacy_functions(hash)
        && matches!(
            (range.start, range.end),
            (0x21583b8, 0x2158742) | (0x16cbe00, 0x16cc0aa) | (0x1bc8c60, 0x1bc8e3b)
        )
}

/// The two small leaf shifts and the packed arithmetic routine have no
/// Windows unwind entry. Require their checked boundaries and callers.
pub(crate) fn loading_leaves(
    hash: &blake3::Hash,
) -> Option<([std::ops::Range<u32>; 2], std::ops::Range<u32>, [u32; 2])> {
    legacy_functions(hash).then_some((
        [0x55aebf0..0x55aec32, 0x55aec40..0x55aec82],
        0x4e5f640..0x4e5f6c3,
        [0x4e5f60e, 0x4e5f621],
    ))
}

/// Only the two checked short packs in this function share a register
/// extract. Both have a direct fall-through successor and no interior entry.
pub(crate) fn worker_pairs(hash: &blake3::Hash, range: std::ops::Range<u32>) -> bool {
    legacy_functions(hash) && range == (0x216df9f..0x216e1f3)
}

/// The sampled packed math and bit field leaves have no runtime function
/// record. Check both exact ranges against the unstarted mapping as well.
pub(crate) fn worker_leaves(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 2]> {
    legacy_functions(hash).then_some([0x9de4a0..0x9de4f4, 0x55c5000..0x55c503c])
}

/// Leaf routines with no unwind table entries. As with the loading
/// workers, require both the image fingerprint and an unchanged stream.
pub(crate) fn memory_leaves(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 6]> {
    legacy_functions(hash).then_some([
        0x53bfe70..0x53c0057,
        0x4d9e070..0x4d9e085,
        0x4d9e090..0x4d9e0aa,
        0x4e95b70..0x4e95b9e,
        0x5123bd0..0x5123c5d,
        0x4e5f640..0x4e5f6c3,
    ])
}

/// Small bounded loading routines without unwind records. No paired
/// replacements or stack-relative operands are needed in these leaves.
pub(crate) fn loop_leaves(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 8]> {
    legacy_functions(hash).then_some([
        0x4eed290..0x4eed2fe,
        0x538a1f0..0x538a1fc,
        0x511e990..0x511ea1e,
        0x4d9d9a0..0x4d9d9e5,
        0x515b1d0..0x515b262,
        0x4fb1110..0x4fb111f,
        0x538d6c0..0x538d83f,
        0x44ede0..0x44edea,
    ])
}

/// Complete, independently bounded intro routines with no unwind rows.
/// Never displace a neighboring instruction in these leaves.
pub(crate) fn intro_leaves(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 9]> {
    legacy_functions(hash).then_some([
        0x247a640..0x247a65b,
        0x4d9e6a0..0x4d9e70f,
        0x4dab720..0x4dab757,
        0x4e3bfd0..0x4e3c053,
        0x4e5e8c0..0x4e5e97d,
        0x4e93b20..0x4e93b88,
        0x4f6f740..0x4f6f7f4,
        0x4f8f9e0..0x4f8f9f1,
        0x5490040..0x5490082,
    ])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OperandPair {
    ZeroBefore,
    AddressBefore,
    RegisterAfter,
    CountAfter,
    PreparedXor,
    StoreAfter,
}

/// All sites are inside hash-checked blocks. The adjacent operation
/// and internal branch targets are checked again by the installer.
pub(crate) fn operand_pair(ip: u32) -> Option<OperandPair> {
    use OperandPair::*;
    Some(match ip {
        0x4d9fedc | 0x4fc7b37 => ZeroBefore,
        0x1886e => AddressBefore,
        0x4fc6ccb | 0x248420d | 0x50c1901 => RegisterAfter,
        0x188f8 | 0x4da8367 | 0x54d3537 => CountAfter,
        0x4e4cb00 => PreparedXor,
        0x4fb102 | 0x537b668 | 0x537b671 => StoreAfter,
        _ => return None,
    })
}

/// Additional checked blocks in the approved main image. Includes a
/// branch past an early return, the prefix before an indirect jump and
/// a switch arm reached via its jump table. Never follow indirect edges.
pub(crate) fn operand_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 12]> {
    legacy_functions(hash).then_some([
        0x3a990..0x3a9c6,
        0x2226040..0x2226126,
        0x439eeb0..0x439eee5,
        0x4dab9b0..0x4daba12,
        0x4db6390..0x4db63f7,
        0x4e4cb00..0x4e4cbff,
        0x4ed3260..0x4ed3288,
        0x5073c90..0x5073cad,
        0x512e470..0x512e49f,
        0x5311e9e..0x5311efc,
        0x5383c00..0x5383c5b,
        0x55bf1c0..0x55bf1e8,
    ])
}

// Additional verified leaf blocks outside unwind rows. Split at existing
// reservations so a later pass cannot displace a previously queued call.
pub(crate) fn gameplay_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 117]> {
    legacy_functions(hash).then_some([
        0x8bd0..0x8c6e,
        0x93520..0x93553,
        0xc6ae0..0xc6b49,
        0x113790..0x1137d2,
        0x156f50..0x156fd9,
        0x178750..0x1787c1,
        0x1d6760..0x1d6788,
        0x1e8110..0x1e8176,
        0x22ba20..0x22ba5f,
        0x3693c0..0x36940c,
        0x5e03e0..0x5e0422,
        0x698f40..0x698f76,
        0x750f60..0x750f90,
        0x84aa50..0x84ab2a,
        0x84f310..0x84f367,
        0x8f6ea0..0x8f6efc,
        0x9da690..0x9da6aa,
        0xad3510..0xad35a9,
        0xb4e590..0xb4e62c,
        0xb74610..0xb746e4,
        0xc213e0..0xc21470,
        0xfa43e0..0xfa4407,
        0x10d3210..0x10d3286,
        0x11849f0..0x1184a1d,
        0x11bf6e0..0x11bf74f,
        0x166a200..0x166a30a,
        0x205a6f0..0x205a740,
        0x2065840..0x2065890,
        0x20a7050..0x20a70a0,
        0x20a7870..0x20a78c0,
        0x21e5770..0x21e57a5,
        0x21ea810..0x21ea845,
        0x25945b0..0x2594613,
        0x2617a20..0x2617a92,
        0x26a17d0..0x26a1809,
        0x2adfbd0..0x2adfc3d,
        0x2ee19e0..0x2ee1a62,
        0x35a1b20..0x35a1ba7,
        0x3937180..0x39371f3,
        0x39509a0..0x3950a13,
        0x395e0e0..0x395e153,
        0x395f3f0..0x395f463,
        0x3964fd0..0x3965043,
        0x3d49300..0x3d49335,
        0x3d797c0..0x3d79833,
        0x3d7e330..0x3d7e365,
        0x3d83110..0x3d8318b,
        0x3d89cb0..0x3d89ce5,
        0x3df4b10..0x3df4ba0,
        0x3e612d0..0x3e61343,
        0x3e6f670..0x3e6f6e3,
        0x3e7bb40..0x3e7bb75,
        0x3f6c510..0x3f6c583,
        0x3f87690..0x3f876c5,
        0x3f94f70..0x3f94feb,
        0x3fb5780..0x3fb57fb,
        0x3fb9e90..0x3fb9ec5,
        0x3ff7070..0x3ff70eb,
        0x4016cc0..0x4016d33,
        0x401f080..0x401f0f3,
        0x40b5fc0..0x40b5ff5,
        0x44b6540..0x44b654f,
        0x4580910..0x45809cd,
        0x4da2ee0..0x4da2f8c,
        0x4dc1d10..0x4dc1d41,
        0x4e65df0..0x4e65e75,
        0x4e72700..0x4e7282b,
        0x4e8db70..0x4e8dbd9,
        0x4ea4d10..0x4ea4d2f,
        0x4ea4f10..0x4ea4f2f,
        0x4eb088d..0x4eb08df,
        0x4eb9b10..0x4eb9b2f,
        0x4ed2690..0x4ed26af,
        0x4f4a930..0x4f4aa1d,
        0x4f82100..0x4f8211f,
        0x4f8a680..0x4f8a707,
        0x4f9bff8..0x4f9c050,
        0x4fce570..0x4fce58f,
        0x4fd0eb0..0x4fd0f25,
        0x4fdec40..0x4fdeceb,
        0x4fe3a40..0x4fe3aa7,
        0x5003870..0x50038e3,
        0x50093e0..0x5009453,
        0x501d3a0..0x501d411,
        0x50803f0..0x508041b,
        0x50a0b60..0x50a0bc1,
        0x50b9200..0x50b92d2,
        0x50ebcd0..0x50ebd01,
        0x510c6f0..0x510c780,
        0x510c7ef..0x510c82f,
        0x510ec40..0x510ed1a,
        0x5151ef0..0x5151f0a,
        0x5192450..0x519245d,
        0x51cba50..0x51cbaad,
        0x51e7180..0x51e71bb,
        0x52040e0..0x52041da,
        0x527b310..0x527b37c,
        0x5285350..0x52853b1,
        0x52a41e0..0x52a4277,
        0x52ab1f0..0x52ab23b,
        0x53227d0..0x5322883,
        0x5384bd0..0x5384c05,
        0x5385b80..0x5385c17,
        0x53b45d0..0x53b4636,
        0x54d8220..0x54d82ab,
        0x55b0860..0x55b088a,
        0x55bc660..0x55bc687,
        0x55be6f0..0x55be7ae,
        0x55beff9..0x55bf04d,
        0x55c25c0..0x55c2633,
        0x55c2d20..0x55c2d55,
        0x55c5fc0..0x55c6033,
        0x55c6930..0x55c6965,
        0x55c76f0..0x55c7746,
        0x55d50d0..0x55d5145,
        0x55d7db0..0x55d7e4f,
        0x56d70d0..0x56d7148,
    ])
}

// Leaf routines and continuations after an early return or jump. The
// count loops start at the end of previously checked prefixes.
// None changes RSP. Keep the indirect tail jumps out of the scan.
pub(crate) fn playback_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 43]> {
    legacy_functions(hash).then_some([
        0x6768a0..0x6768ef,
        0x6a7e70..0x6a7e91,
        0x1fb5030..0x1fb5051,
        0x2220a30..0x2220a46,
        0x26708c0..0x2670929,
        0x29784d0..0x29784ea,
        0x2ae2730..0x2ae2783,
        0x2db7cb0..0x2db7cca,
        0x35b0820..0x35b08a7,
        0x35b08b0..0x35b0937,
        0x39606d0..0x39606ea,
        0x3961090..0x39610aa,
        0x3968890..0x39688aa,
        0x3d1a7f0..0x3d1a80a,
        0x3d39630..0x3d3964a,
        0x3d49d30..0x3d49d4a,
        0x3fa7090..0x3fa70aa,
        0x3fe0e70..0x3fe0e8a,
        0x40013b0..0x40013ca,
        0x40260f0..0x402610a,
        0x40ada10..0x40ada31,
        0x4dd373b..0x4dd37fe,
        0x4e7282b..0x4e729ec,
        0x4ea4d2f..0x4ea4da0,
        0x4eb9b2f..0x4eb9ba0,
        0x4ed26af..0x4ed2720,
        0x4f55ac9..0x4f55b8c,
        0x4f68160..0x4f681f0,
        0x4f8211f..0x4f82190,
        0x501ede1..0x501ee37,
        0x50b9deb..0x50b9dfd,
        0x50b9e06..0x50b9e18,
        0x510c82f..0x510c8a0,
        0x5110782..0x51107c6,
        0x51a29d2..0x51a29e3,
        0x530b970..0x530b98d,
        0x53b11f0..0x53b1272,
        0x54473b4..0x5447406,
        0x55b38fb..0x55b394b,
        0x55bf7c0..0x55bf7eb,
        0x55c2780..0x55c279a,
        0x55c3546..0x55c358a,
        0x55d76b0..0x55d77ef,
    ])
}

// Short register operations with audited neighbors in the approved image.
// These are separate from the repeated signed pack and extract idiom.
pub(crate) fn stream_pair(start: u32) -> bool {
    matches!(
        start,
        0x6e24e
            | 0x79858
            | 0x79d03
            | 0x9bf76
            | 0x1cfbc4
            | 0x29b697
            | 0x3d895b
            | 0x3e252b
            | 0x78ccd0
            | 0x8480a3
            | 0x885b27
            | 0xf4829c
            | 0x12d99cb
            | 0x13d54d2
            | 0x13f5288
            | 0x147460d
            | 0x16cbf5a
            | 0x1896039
            | 0x1896056
            | 0x1b7fcbe
            | 0x1bf488f
            | 0x1df0bc7
            | 0x25f67ff
            | 0x292dd9d
            | 0x2b7410b
            | 0x2b9ad18
            | 0x2e7cac0
            | 0x42a5f42
            | 0x442eb83
            | 0x4eca27e
            | 0x4f3699e
            | 0x4f3cb20
            | 0x4fce7fc
            | 0x505f2e4
            | 0x50eb84e
            | 0x51b60f5
            | 0x51c0a3c
            | 0x51cbf35
            | 0x524adcb
            | 0x5250b2f
            | 0x52916ce
            | 0x542251d
            | 0x54437c2
            | 0x545049e
            | 0x5464bff
            | 0x547bfc0
            | 0x552859e
            | 0x5aeadf1
    )
}

// Checked entry blocks between unwind rows. Stop before calls, stack
// changes or jump-table data. The installer verifies the mapping again.
pub(crate) fn stream_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 33]> {
    legacy_functions(hash).then_some([
        0x19b9f0..0x19ba6a,
        0x5e11c0..0x5e1200,
        0x66a1f0..0x66a27d,
        0x677f40..0x677f56,
        0x6ecc60..0x6eccda,
        0x713410..0x713448,
        0x78ccd0..0x78cd07,
        0x830040..0x8300b8,
        0x967d10..0x967f51,
        0xcfee80..0xcfeeb4,
        0xd418d0..0xd4191c,
        0x12ec490..0x12ec4e2,
        0x2737da0..0x2737dd5,
        0x32a76d0..0x32a7743,
        0x35a6540..0x35a65b8,
        0x39b39f0..0x39b3a25,
        0x3d13d20..0x3d13d93,
        0x3faee90..0x3faeec5,
        0x4db05a0..0x4db0662,
        0x4e777c0..0x4e77801,
        0x4f9bea0..0x4f9bff8,
        0x5003780..0x50037b5,
        0x5030cd0..0x5030cef,
        0x50879f0..0x5087a14,
        0x50e9ae0..0x50e9b54,
        0x510c79f..0x510c7ef,
        0x5168b10..0x5168b71,
        0x521f360..0x521f412,
        0x5220e40..0x5220ea1,
        0x526ac10..0x526ac2b,
        0x55aa1e4..0x55aa21b,
        0x55be030..0x55be050,
        0x55c90e0..0x55c910d,
    ])
}

/// Checked short operations in the approved main image. Each displaced
/// boundary was checked for direct entries. The rewriter also verifies
/// both instruction forms and the enclosing block before combining them.
pub(crate) fn play_pair(start: u32) -> bool {
    matches!(
        start,
        0x6e276
            | 0x9aef8
            | 0xd07ad
            | 0xf02e9
            | 0x1cfc7b
            | 0x1efbd1
            | 0x2544a5
            | 0x2b0807
            | 0x2b0e3e
            | 0x2b52cc
            | 0x2b52fc
            | 0x3e242d
            | 0x5e08cc
            | 0x655264
            | 0x6d9cf9
            | 0x847fe7
            | 0x8480ab
            | 0xb58f42
            | 0xc1280c
            | 0xd5b9a5
            | 0xd5c039
            | 0xdf151f
            | 0xeb8a5b
            | 0xee9a34
            | 0xeea03a
            | 0xf01d58
            | 0xf4823e
            | 0x101dc20
            | 0x10873b0
            | 0x12d4036
            | 0x1560073
            | 0x1895fe0
            | 0x189600e
            | 0x189605a
            | 0x190e350
            | 0x1bf4901
            | 0x20d12ae
            | 0x23d8776
            | 0x23d87ff
            | 0x26054b1
            | 0x265ebd7
            | 0x26634dc
            | 0x2682a63
            | 0x27430e7
            | 0x2b9adcf
            | 0x2ba4fa9
            | 0x32bf7e3
            | 0x35a7816
            | 0x47e44d2
            | 0x4e496c5
            | 0x4eb0a8d
            | 0x4ef1222
            | 0x4ef26f6
            | 0x4ef70ef
            | 0x4f29093
            | 0x4f3ca67
            | 0x4f893ba
            | 0x4fc3c61
            | 0x4fc3c6e
            | 0x50180cd
            | 0x501811f
            | 0x506f8c8
            | 0x50932c5
            | 0x50c446b
            | 0x514ebe9
            | 0x514ec13
            | 0x5153a61
            | 0x517b0f6
            | 0x51c0bab
            | 0x5250d50
            | 0x5290f0e
            | 0x52edac9
            | 0x5320a10
            | 0x5320a76
            | 0x5381e5f
            | 0x53b63ae
            | 0x55d49eb
            | 0x55d4ff8
    )
}

/// Verified code outside runtime function rows. These ranges exclude
/// embedded tables, calls and stack manipulation.
pub(crate) fn play_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 46]> {
    legacy_functions(hash).then_some([
        0xb5ab0..0xb5ae4,
        0x2949e6..0x2949fa,
        0x3412b5..0x341332,
        0x44e0b0..0x44e113,
        0x70612d..0x70616b,
        0x831ba0..0x831c41,
        0xa1e2e2..0xa1e31f,
        0xcf9d40..0xcf9d4d,
        0x10e6876..0x10e6882,
        0x11bdee0..0x11bdf3c,
        0x135a3b0..0x135a454,
        0x2742190..0x27421cc,
        0x394dca0..0x394dcba,
        0x3d822b0..0x3d822ca,
        0x3e549e0..0x3e549ff,
        0x4d9df1f..0x4d9df2b,
        0x4d9ffab..0x4d9fff3,
        0x4db6400..0x4db640d,
        0x4e1625d..0x4e1629b,
        0x4e98f70..0x4e98f88,
        0x4e99020..0x4e9903a,
        0x4ea33b9..0x4ea33c7,
        0x4ead280..0x4ead2cc,
        0x4eb0870..0x4eb088d,
        0x4eb91f4..0x4eb9201,
        0x4ee9598..0x4ee95ca,
        0x4f226a0..0x4f226da,
        0x4f508c0..0x4f508dd,
        0x4f6f81e..0x4f6f880,
        0x4f86cf0..0x4f86d64,
        0x4fa9389..0x4fa93ad,
        0x4fbbe4d..0x4fbbe65,
        0x4fc3c20..0x4fc3c95,
        0x4fdcb20..0x4fdcb51,
        0x4ff8f80..0x4ff9000,
        0x4ffb746..0x4ffb7b0,
        0x510c780..0x510c79d,
        0x51332a0..0x51332e7,
        0x513f9b0..0x513fa40,
        0x5161c6a..0x5161c83,
        0x51d06b0..0x51d0706,
        0x53a4b90..0x53a4c15,
        0x53c3d50..0x53c3d6a,
        0x55c90b1..0x55c90df,
        0x55c910d..0x55c913f,
        0x55d8374..0x55d838a,
    ])
}

/// Short operations with independently verified neighbors in the known
/// image. The rewriter checks the operation, its partner and branch targets.
pub(crate) fn scene_pair(start: u32) -> bool {
    matches!(
        start,
        0x4900c
            | 0x9a60a
            | 0x12266f
            | 0x139dc6
            | 0x1efba0
            | 0x22b246
            | 0x22c45d
            | 0x26b4c4
            | 0x2b5201
            | 0x5e0641
            | 0x6d26f0
            | 0x76f507
            | 0x89452f
            | 0xb5b145
            | 0xe4eb47
            | 0x1099fdc
            | 0x109a019
            | 0x1153f23
            | 0x1896012
            | 0x189603d
            | 0x19c8252
            | 0x21c2f77
            | 0x23cb6d3
            | 0x23d8863
            | 0x2591f08
            | 0x2592539
            | 0x2bc88e7
            | 0x35a4a58
            | 0x3de75b8
            | 0x3e42795
            | 0x4296013
            | 0x429bab6
            | 0x42a5e42
            | 0x43950f1
            | 0x4e94235
            | 0x4efdf3e
            | 0x4f18204
            | 0x4f299c4
            | 0x4f3caa1
            | 0x5006235
            | 0x50c04ce
            | 0x50c175a
            | 0x514bcce
            | 0x514bd89
            | 0x51539a1
            | 0x5164fe7
            | 0x52486ce
            | 0x52508b4
            | 0x52dd567
            | 0x52df3ca
            | 0x52df48b
            | 0x52f4517
            | 0x537ab54
            | 0x541f3a3
    )
}

/// Checked leaf routines and individual branch arms outside runtime rows.
/// No unwinding, stack manipulation or embedded tables in these ranges.
pub(crate) fn scene_blocks(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 23]> {
    legacy_functions(hash).then_some([
        0x7a980..0x7a9c4,
        0x1e6b20..0x1e6b97,
        0x294938..0x294942,
        0x9ef060..0x9ef077,
        0x2159175..0x21591b3,
        0x26784b0..0x26785dc,
        0x4acec20..0x4acec36,
        0x4e3daf0..0x4e3db29,
        0x4e67260..0x4e672af,
        0x4eb37f0..0x4eb384d,
        0x4ec2e40..0x4ec2e70,
        0x4ed1e80..0x4ed1f3f,
        0x4eef370..0x4eef394,
        0x4f181e0..0x4f18273,
        0x4f5f426..0x4f5f431,
        0x4fa8620..0x4fa864e,
        0x5073c40..0x5073c5f,
        0x514f4a0..0x514f53c,
        0x517f8a0..0x517f902,
        0x53205c0..0x53205dc,
        0x55bf140..0x55bf1b8,
        0x55cbb90..0x55cbc79,
        0x55d5ee0..0x55d5f86,
    ])
}

/// Additional short vector pairs with verified boundaries in the approved
/// main image. No direct branch enters the displaced second instruction.
pub(crate) fn simd_pair(start: u32) -> bool {
    matches!(
        start,
        0x48da5e | 0x48da85 | 0x1d5aabf | 0x4d9fd3a | 0x4d9fd82 | 0x4fc7b72 | 0x4fc7b85 | 0x537b660
    )
}

/// Four-byte vector operations with a checked fall-through. Only used
/// after verifying the main image and the complete enclosing function.
pub(crate) fn intro_pair(start: u32) -> bool {
    matches!(
        start,
        0x54c04b3 | 0x54c04cb | 0x4dbdf0e | 0x4e5f158 | 0x4fc7b9b
    )
}

/// Called only after the parent image passes legacy_functions. Each
/// sequence has a checked direct fall-through with no interior entry.
pub(crate) fn loading_loop_pair(start: u32) -> bool {
    matches!(start, 0x4e5f1a6 | 0x4dbdee6 | 0x2b7732c)
}

/// Complete straight-line pairs with no external entry to their interiors.
pub(crate) fn memory_vectors(hash: &blake3::Hash) -> Option<[std::ops::Range<u32>; 2]> {
    legacy_functions(hash).then_some([0x216e758..0x216e762, 0x217e869..0x217e8dc])
}

/// Complete startup function sampled repeatedly on AVX-only hosts.
pub(crate) fn startup_bmi(hash: &blake3::Hash) -> Option<std::ops::Range<u32>> {
    hash.to_hex()
        .starts_with(BUILD_1_0_2_1)
        .then_some(0x216e2fe..0x216e77d)
}

type VectorLoops = (std::ops::Range<u32>, &'static [std::ops::Range<u32>]);

/// Function boundaries and repeated regions sampled before first present.
pub(crate) fn startup_vectors(hash: &blake3::Hash, basic: bool) -> Option<&'static [VectorLoops]> {
    const LOOPS: &[VectorLoops] = &[
        (0x5552ed0..0x5553097, &[0x5552f85..0x5553066]),
        (0x554f280..0x554f459, &[0x554f379..0x554f416]),
        (
            0x248e070..0x248f3f9,
            &[
                0x248e4ad..0x248e517,
                0x248e5eb..0x248e655,
                0x248e737..0x248edcb,
            ],
        ),
    ];
    hash.to_hex()
        .starts_with(BUILD_1_0_2_1)
        .then_some(if basic { &LOOPS[..2] } else { LOOPS })
}
