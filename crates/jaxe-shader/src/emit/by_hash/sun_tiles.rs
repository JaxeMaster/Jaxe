//! CS_DepthProcessingHBO and CS_DepthProcessing, its build without the HBO
//! part, write one flag byte per 16 x 16 tile for the shadow classifier. Use an equivalent mask and shift-add on Radeon
//! to avoid blocks of missing sunlight. JAXE_SUN_TILE_PACK=0 opts out.
use super::Code;

const DEPTH: (usize, u64) = (7424, 0x7c6d_ae8c_1b0c_607b);
const DEPTH_NO_HBO: (usize, u64) = (5376, 0xef59_5edc_73bc_edba);

// Save the high nibble before s20 is overwritten. s8 at 0x1354 comes
// from a choice between 2 and (s21 & 15), so addition cannot carry into
// the upper nibble. Neither instruction's SCC result is consumed.
const PACK: &[Code] = &[
    Code {
        len: DEPTH.0,
        fnv: DEPTH.1,
        from: 0x1330,
        to: 0x1334,
        words: &[0x8709_148f], // s_and_b32 s9, 15, s20
        every_host: true,
    },
    Code {
        len: DEPTH.0,
        fnv: DEPTH.1,
        from: 0x1354,
        to: 0x1358,
        words: &[0x98ae_0809], // s_lshl4_add_u32 s46, s9, s8
        every_host: true,
    },
];

// CS_DepthProcessing (6298cb5bfeb38e94) packs the same byte. s16 is the OR
// over the wave, loaded over at 0xc80. s10 at 0xca4 comes from a choice
// between 2 and (s17 & 15). Neither instruction's SCC result is consumed.
// From larp #1676 by gamingwithhomie (GPL-3.0-or-later), which credits
// clemthohere's NEAT for finding this program.
const PACK_NO_HBO: &[Code] = &[
    Code {
        len: DEPTH_NO_HBO.0,
        fnv: DEPTH_NO_HBO.1,
        from: 0xc6c,
        to: 0xc70,
        words: &[0x870b_108f], // s_and_b32 s11, 15, s16
        every_host: true,
    },
    Code {
        len: DEPTH_NO_HBO.0,
        fnv: DEPTH_NO_HBO.1,
        from: 0xca4,
        to: 0xca8,
        words: &[0x98ac_0a0b], // s_lshl4_add_u32 s44, s11, s10
        every_host: true,
    },
];

pub(super) fn rules(len: usize, fnv: u64) -> &'static [Code] {
    if crate::native::sun_tile_pack_enabled() {
        pack(len, fnv)
    } else {
        &[]
    }
}

fn pack(len: usize, fnv: u64) -> &'static [Code] {
    match (len, fnv) {
        DEPTH => PACK,
        DEPTH_NO_HBO => PACK_NO_HBO,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_pack_reads_high_before_reload_and_low_after_readfirstlane() {
        for (program, places, text) in [
            (DEPTH, [0x1330, 0x1354], ["s_and_b32 s9, 15, s20", "s_lshl4_add_u32 s46, s9, s8"]),
            (
                DEPTH_NO_HBO,
                [0xc6c, 0xca4],
                ["s_and_b32 s11, 15, s16", "s_lshl4_add_u32 s44, s11, s10"],
            ),
        ] {
            let edits = pack(program.0, program.1);
            assert_eq!(edits.len(), 2);
            for ((edit, from), text) in edits.iter().zip(places).zip(text) {
                assert_eq!((edit.len, edit.fnv), program);
                assert_eq!((edit.from, edit.to, edit.words.len()), (from, from + 4, 1));
                let bytes: Vec<_> = [edit.words[0], 0xbf81_0000]
                    .iter()
                    .flat_map(|w: &u32| w.to_le_bytes())
                    .collect();
                assert_eq!(crate::gfx10::decode(&bytes).unwrap()[0].text(true), text);
            }
        }
    }

    #[test]
    fn tile_pack_preserves_the_flag_byte_and_drops_upper_bits() {
        for high in 0..=255u32 {
            for low in 0..=15u32 {
                let original = ((high << 4) | low) & 255;
                assert_eq!(((high & 15) << 4) + low, original);
            }
        }
        for (len, fnv) in [DEPTH, DEPTH_NO_HBO] {
            assert!(pack(len + 4, fnv).is_empty());
            assert!(pack(len, fnv ^ 1).is_empty());
            // Off unless a Radeon card selected it.
            assert!(rules(len, fnv).is_empty());
        }
    }
}
