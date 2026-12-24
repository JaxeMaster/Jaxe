//! The title hands its shadow passes a list of 16-pixel tiles packed as `x | y << 8 | flags << 16`, so in a render
//! wider than 4096 the tiles past column 255 name one on the left and stay without light. No reader tests the top
//! flag, so [`widen`] packs `x | y << 9 | flags << 17` in the two programs that write the list and the 32 that read
//! it. It changes shifts and field masks only: the code keeps its length, and by [`keep_id`] its program id.
//!
//! The limit and the shape of its readers were found by VI-Ultrawide (see THIRD-PARTY.md).

use std::sync::atomic::{AtomicU32, Ordering};

use jaxe_shader::HwStage;
use jaxe_shader::spirv::program_id;

const STOCK_WIDTH: u32 = 4096;
static OUTPUT_WIDTH: AtomicU32 = AtomicU32::new(0);

/// The width of the output the title starts with, told before its first program is made. No render is wider.
pub fn plan_output_width(width: u32) {
    OUTPUT_WIDTH.store(width, Ordering::Relaxed);
}

/// Whether the running title can go to `width`: past 4096 only where its programs were made for that.
pub fn takes_output_width(width: u32) -> bool {
    width <= STOCK_WIDTH || planned()
}

pub(super) fn planned() -> bool {
    OUTPUT_WIDTH.load(Ordering::Relaxed) > STOCK_WIDTH
}

/// The program that serves the planned output where the title's own `code` does not.
pub(super) fn corrected(code: &[u8], stage: HwStage) -> Option<Vec<u8>> {
    if stage == HwStage::Cs && planned() { widen(code) } else { None }
}

/// `code` with the wide list, or None for a program that has nothing to do with it.
fn widen(code: &[u8]) -> Option<Vec<u8>> {
    let mut words: Vec<u32> = code.as_chunks().0.iter().map(|&word| u32::from_le_bytes(word)).collect();
    let w = words.as_mut_slice();
    if !(scalar_reader(w) || vector_reader(w) || writer(w) || file_writer(w)) {
        return None;
    }
    keep_id(w, program_id(code));
    Some(words.iter().flat_map(|w| w.to_le_bytes()).collect())
}

/// `s_bfe_u32` of x and of y from one register, its flags taken by another or, before them, by `s_pack_hh_b32_b16`.
fn scalar_reader(w: &mut [u32]) -> bool {
    for at in 1..w.len().saturating_sub(7) {
        let entry = w[at] & 0xff;
        let is = |k: usize, op: u32| w[k] & 0xff80_ffff == op | entry;
        let field = |k: usize, bits: u32| is(k, 0x9380_ff00) && w[k + 1] == bits;
        if !field(at, 0x8_0000) || !field(at + 2, 0x8_0008) {
            continue;
        }
        if is(at - 1, 0x9a00_8000) {
            // s_lshr_b32 by 17. It writes SCC, as the s_bfe_u32 behind it does.
            w[at - 1] = w[at - 1] & 0x7f_0000 | 0x9000_9100 | entry;
        } else if let Some(flags) = [at + 4, at + 6].into_iter().find(|&k| field(k, 0x10_0010)) {
            w[flags + 1] = 0xf_0011;
        } else {
            continue;
        }
        w[at + 1] = 0x9_0000;
        w[at + 3] = 0x8_0009;
        return true;
    }
    false
}

/// `v_bfe_u32` of x and of y from a loaded register whose upper half is the flags. The `s_waitcnt` before them, which
/// the translator does not need, gives the room to shift that register: y and flags are then where every read expects them.
fn vector_reader(w: &mut [u32]) -> bool {
    for at in 0..w.len().saturating_sub(5) {
        let entry = w[at + 2] & 0xff;
        let field = |k: usize, operands: u32| w[k] & !0xff == 0xd548_0000 && w[k + 1] == operands | entry;
        if w[at] >> 16 != 0xbf8c || !field(at + 1, 0x0221_0100) || !field(at + 3, 0x0221_1100) {
            continue;
        }
        if (at + 5..w.len() - 1).any(|k| field(k, 0x0241_2100)) {
            w[at] = w[at + 1];
            w[at + 1] = 0x0225_0100 | entry;
            w[at + 2] = 0x2c00_0081 | entry << 17 | entry << 9; // v_lshrrev_b32 by 1
            return true;
        }
    }
    false
}

/// `v_lshl_or_b32 tile, y, 8, x` and, a word later, `v_lshl_or_b32 _, flags, 16, tile`, once for each of the 25 lists.
fn writer(w: &mut [u32]) -> bool {
    let is_pack = |&at: &usize| {
        w[at] & !0xff == 0xd76f_0000
            && w[at + 1] >> 9 & 0x1ff == 128 + 8
            && w[at + 3] & !0xff == 0xd76f_0000
            && w[at + 4] >> 9 == (128 + 16) | (256 | w[at] & 0xff) << 9
    };
    let packs: Vec<usize> = (0..w.len().saturating_sub(4)).filter(is_pack).collect();
    if packs.len() != 25 {
        return false;
    }
    for at in packs {
        w[at + 1] += 1 << 9;
        w[at + 4] += 1 << 9;
    }
    true
}

/// The writers as the archive's shader files hold them: `v_lshlrev_b32` of y by 8 and of flags by 16 for a `v_or3_b32`.
fn file_writer(w: &mut [u32]) -> bool {
    for at in 0..w.len().saturating_sub(4) {
        let [y, flags] = [w[at], w[at + 1]].map(|shift| shift >> 9 & 0xff);
        let shifted = |by: u32, r: u32| 0x3400_0080 | by | r << 17 | r << 9;
        if w[at] == shifted(8, y)
            && w[at + 1] == shifted(16, flags)
            && w[at + 3] & !0xff == 0xd772_0000
            && w[at + 4] & 0x1ff == 256 | y
            && w[at + 4] >> 18 == 256 | flags
        {
            w[at] += 1;
            w[at + 1] += 1;
            return true;
        }
    }
    false
}

/// Gives `w` the program id `id`, by which the translator knows some of these programs, through the unused operands
/// of three `s_code_end` behind the program. One operand leads to 2^16 hashes from the front, one to 2^16 from the
/// back; the third varies the front until the two meet.
fn keep_id(w: &mut [u32], id: u32) {
    const S_ENDPGM: u32 = 0xbf81_0000;
    const S_CODE_END: u32 = 0xbf9f_0000;
    const PRIME: u32 = 0x0100_0193;
    const INVERSE: u32 = 0x359c_449b;
    let on = |hash: u32, word: u32| word.to_le_bytes().iter().fold(hash, |h, &b| (h ^ u32::from(b)).wrapping_mul(PRIME));
    let back = |hash: u32, word: u32| word.to_le_bytes().iter().rfold(hash, |h, &b| h.wrapping_mul(INVERSE) ^ u32::from(b));
    let end = [S_ENDPGM, S_CODE_END, S_CODE_END, S_CODE_END];
    let Some(at) = w.windows(4).position(|w| w == end).map(|at| at + 1) else { return };
    let front = w[..at].iter().fold(0x811c_9dc5, |h, &w| on(h, w));
    let rear = w[at + 3..].iter().rfold(id, |h, &w| back(h, w));
    let operands = || S_CODE_END..=S_CODE_END | 0xffff;
    let met: std::collections::HashMap<u32, u32> = operands().map(|last| (back(rear, last), last)).collect();
    let found = operands().find_map(|first| {
        let front = on(front, first);
        operands().find_map(|middle| Some([first, middle, *met.get(&on(front, middle))?]))
    });
    if let Some(found) = found {
        w[at..at + 3].copy_from_slice(&found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jaxe_shader::gfx10::exec::{EXEC, Host, Machine, Program, Wave};

    const END: [u32; 4] = [0xbf81_0000, 0xbf9f_0000, 0xbf9f_0000, 0xbf9f_0000];
    /// The entry in s10 and v0, then x, y and flags in 13, 14 and 12, in the three forms the title has.
    const READERS: [(&str, &[u32], bool); 3] = [
        ("s_pack_hh", &[0x9a0c_800a, 0x938d_ff0a, 0x8_0000, 0x938e_ff0a, 0x8_0008], false),
        ("s_bfe", &[0xbf80_0000, 0x938d_ff0a, 0x8_0000, 0x938e_ff0a, 0x8_0008, 0x938c_ff0a, 0x10_0010], false),
        (
            "v_bfe",
            &[0xbf8c_3f70, 0xd548_000d, 0x0221_0100, 0xd548_000e, 0x0221_1100, 0xd548_000c, 0x0241_2100],
            true,
        ),
    ];

    fn code(words: &[u32]) -> Vec<u8> {
        words.iter().chain(&END).flat_map(|w| w.to_le_bytes()).collect()
    }

    /// x in v4, y in v3 and flags in v1 to the entry in v32.
    fn database_writer() -> Vec<u8> {
        code(&[0xd76f_001f, 0x0411_1103, 0xbf80_0000, 0xd76f_0020, 0x047d_2101].repeat(25))
    }

    /// x in v1, y in v2 and flags in v3 to the entry in v37.
    fn file_copy_writer() -> Vec<u8> {
        code(&[0x3404_0488, 0x3406_0690, 0xbf80_0000, 0xd772_0025, 0x040e_0302])
    }

    struct Nothing;
    impl Host for Nothing {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool {
            false
        }
    }

    fn run(code: &[u8], set: impl Fn(&mut Wave)) -> Wave {
        let program = Program::new(code, false).unwrap();
        let mut wave = Wave::new(0);
        wave.s[usize::from(EXEC)] = 1;
        set(&mut wave);
        let mut host = Nothing;
        let mut machine = Machine::new(&program, wave, &mut host);
        machine.run().unwrap();
        machine.wave
    }

    /// What each reader gets for the tile (x, y) with `flags`, through each writer, after `edit` of all of them.
    fn through_the_list(edit: impl Fn(Vec<u8>) -> Vec<u8>, [x, y, flags]: [u32; 3]) -> Vec<[u32; 3]> {
        let database = run(&edit(database_writer()), |w| [w.v[4][0], w.v[3][0], w.v[1][0]] = [x, y, flags]).v[32][0];
        let file = run(&edit(file_copy_writer()), |w| [w.v[1][0], w.v[2][0], w.v[3][0]] = [x, y, flags]).v[37][0];
        let mut read = Vec::new();
        for entry in [database, file] {
            for (_, reader, vector) in READERS {
                let end = run(&edit(code(reader)), |w| [w.s[10], w.v[0][0]] = [entry; 2]);
                read.push([13, 14, 12].map(|r| if vector { end.v[r][0] } else { end.s[r] }));
            }
        }
        read
    }

    #[test]
    fn a_tile_past_column_255_reaches_every_reader_only_in_the_wide_programs() {
        let stock = |code| code;
        let wide = |code: Vec<u8>| widen(&code).unwrap();
        for tile in [[0, 0, 0x2004], [255, 134, 0x3fff]] {
            assert_eq!(through_the_list(stock, tile), [tile; 6]);
            assert_eq!(through_the_list(wide, tile), [tile; 6]);
        }
        let [x, y, flags] = [479, 134, 0x3a81];
        assert!(through_the_list(stock, [x, y, flags]).iter().all(|read| read[0] == x - 256));
        assert_eq!(through_the_list(wide, [x, y, flags]), [[x, y, flags]; 6]);
    }

    #[test]
    fn a_wide_program_keeps_its_length_and_id() {
        let readers = READERS.map(|(_, reader, _)| code(reader));
        for stock in readers.into_iter().chain([database_writer(), file_copy_writer()]) {
            let wide = widen(&stock).unwrap();
            assert_ne!(wide, stock);
            assert_eq!((wide.len(), program_id(&wide)), (stock.len(), program_id(&stock)));
        }
    }

    #[test]
    fn bytes_unpacked_without_the_flags_are_no_tile() {
        for (name, reader, _) in READERS {
            let mut other = reader.to_vec();
            match name {
                "s_pack_hh" => other[0] = 0xbf80_0000,
                _ => other.truncate(5),
            }
            assert_eq!(widen(&code(&other)), None, "{name}");
        }
        let other = [0xd76f_001f, 0x0411_1103, 0xbf80_0000, 0xd76f_0020, 0x047d_2101].repeat(6);
        assert_eq!(widen(&code(&other)), None, "another program's bytes");
    }

    #[test]
    fn an_output_up_to_4096_keeps_the_titles_programs_and_goes_no_wider() {
        use super::super::backend::{Program as Source, Recipe};
        assert!(!planned() && takes_output_width(4096) && !takes_output_width(4098));
        let stock = code(READERS[0].1);
        let recipe = Recipe::resolve(stock.as_slice(), HwStage::Cs, jaxe_shader::spirv::StageInputs::default());
        assert!(matches!(recipe.program, Source::Title));
    }

    #[test]
    #[ignore = "reads the title's shaders.rpf from config.toml's game"]
    fn the_archive_has_two_writers_and_32_readers_of_the_list() {
        use super::super::shipped::{Shipped, program_names, source_hash};
        use std::collections::{BTreeSet, HashMap};
        const PROGRAMS: [u32; 34] = [
            0x3ae2_6685, 0x7914_e6a7, 0x9de7_f4ae, 0x8b95_7433, 0x38bd_19c2, 0x4b86_febb, 0x8d12_8a5b, 0xfb08_4a24,
            0x795c_a349, 0xee7e_9e92, 0xd0b4_b5d0, 0xd04e_c552, 0x4cf8_171b, 0xcdee_871a, 0xfeac_3811, 0x7051_2bc9,
            0xbba1_9aa8, 0x64e9_74fa, 0x811f_9478, 0xdfed_49c4, 0x76bc_4f8e, 0xc7dc_d663, 0xf080_b0cf, 0xb520_9f3b,
            0x6fcc_4cb0, 0x596b_22d4, 0xc62f_8300, 0xf382_4cb5, 0x44d5_1a6b, 0xddbc_f64c, 0x3a87_e43f, 0xcb27_e24b,
            0x423a_d4fb, 0x9471_e6d4,
        ];
        let game = jaxe_core::paths::configured("game").expect("game in config.toml");
        let names: HashMap<u64, String> = program_names(&game).unwrap().into_iter().collect();
        let db = Shipped::open(&game).unwrap();
        let (mut found, mut named) = (BTreeSet::new(), BTreeSet::new());
        for k in 0..db.compute_count() {
            let c = db.compute(k).unwrap();
            let Some(wide) = widen(c.code) else { continue };
            let id = program_id(c.code);
            assert_eq!((wide.len(), program_id(&wide)), (c.code.len(), id), "{id:08x}");
            found.insert(id);
            let hash = source_hash(c.meta).unwrap();
            named.insert(names[&u64::from_le_bytes(hash[..8].try_into().unwrap())].clone());
        }
        assert_eq!(found, BTreeSet::from(PROGRAMS));
        let mut files = BTreeSet::new();
        super::super::precompile::visit_shipped_shaders(&game, "", |name, container| {
            let Ok(container) = container else { return };
            let programs = container.parts.iter().filter_map(|part| jaxe_shader::native::native_programs(part.data).ok());
            if programs.flatten().any(|p| widen(&p.code).is_some()) {
                files.insert(name.to_owned());
            }
        })
        .unwrap();
        assert_eq!(files, named, "the shader files of the same programs");
    }
}
