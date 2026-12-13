//! The title's depth of field off (opt-in: `JAXE_DOF=off` removes it): the programs that work out a
//! pixel's circle of confusion end with a clamp to 23 pixels, `v_med3_f32 coc, x, low, 23.0`, `low` being
//! -23.0 (`s_mov_b32 low, -23.0` earlier) or 0 where one side only is wanted. Each such clamp becomes
//! `v_mov_b32 coc, 0` and two `s_nop` (the same three dwords): every pixel is in focus and the blur passes
//! have nothing to spread. (The shape and the words are from another GPL-3.0 project's switch of the same
//! effect.)
//!
//! The container's bytes are changed before anything reads them, so the translation cache keys the
//! changed container on its own (only these few programs translate again, once; the rest of the cache
//! stays) and their pipelines are named by the code they hold. The program keeps the name of its original
//! bytes ([`crate::pipeline`]'s hash), which replacements and logs go by.

use std::sync::OnceLock;

use jaxe_shader::{Container, FourCC, HwStage, gfx10};

/// Whether depth of field is taken out (`JAXE_DOF=off` or `JAXE_DOF=0`).
/// Opt-in, so the title's own depth of field and the existing shader caches stay untouched
/// unless it is asked for: the reference build runs with the title's depth of field on.
fn off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        let disable = std::env::var("JAXE_DOF").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "off" | "0" | "false" | "no"
            )
        });
        if disable {
            tracing::info!("depth of field: off (JAXE_DOF=off)");
        }
        disable
    })
}

const MAX: u32 = 0x41b8_0000; // 23.0
const MIN: u32 = 0xc1b8_0000; // -23.0
const LITERAL: u32 = 0xff;
const ZERO: u32 = 0x80; // the inline constant 0
const NOP: u32 = 0xbf80_0000;

/// The words to change in `code` (a pixel or compute program's GFX10 code): byte offset and new word.
fn clamps(code: &[u8]) -> Vec<(usize, u32)> {
    let Ok(insns) = gfx10::decode(code) else {
        return Vec::new();
    };
    let mut lows: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for i in &insns {
        match *i.words.as_slice() {
            // s_mov_b32 s<d>, -23.0
            [w, MIN] if w & 0xff80_ffff == 0xbe80_03ff => lows.push((w >> 16) & 0x7f),
            // v_med3_f32 with no abs, clamp or output modifiers, its high bound the literal 23.0
            [w0, w1, MAX] if w0 >> 8 == 0x00d5_5700 && w1 >> 27 == 0 => {
                let (low, high) = ((w1 >> 9) & 0x1ff, (w1 >> 18) & 0x1ff);
                if high == LITERAL && (low == ZERO || lows.contains(&low)) {
                    let mov = 0x7e00_0200 | ((w0 & 0xff) << 17) | ZERO;
                    out.extend([(i.offset, mov), (i.offset + 4, NOP), (i.offset + 8, NOP)]);
                }
            }
            _ => {}
        }
    }
    out
}

/// `bytes` with the depth of field's clamps zeroed when it is off and the container is one of its programs;
/// otherwise as they are.
pub(crate) fn container(bytes: &[u8], hash: &str) -> Vec<u8> {
    let mut out = bytes.to_vec();
    if !off() || !PROGRAMS.contains(&hash) {
        return out;
    }
    // A copy of each for study (`JAXE_DOF_DUMP=<folder>`): the archive keeps most of them compressed.
    if let Some(dir) = std::env::var_os("JAXE_DOF_DUMP") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            std::path::Path::new(&dir).join(format!("{hash}.dxbc")),
            bytes,
        );
    }
    let changed = repack(&mut out);
    tracing::info!(
        program = hash,
        clamps = changed,
        "depth of field: one of its programs met"
    );
    out
}

/// In `container` (a copy, changed in place): each native program blob of its `DXIL` part (`XDAT` entries of
/// the native kind, each an `XBCH` zlib stream of the code) inflated, its clamps zeroed ([`clamps`]) and
/// deflated again into the same slot. Only the stream's packed size in its header changes: the inflater reads
/// that much and stops at the stream's end, so nothing after the blob moves. A blob whose new stream would not
/// fit its slot is left as it was. The count of clamps zeroed.
fn repack(container: &mut [u8]) -> usize {
    const XDAT: usize = 0x18;
    const NATIVE: u32 = 0x0d;
    const XBCH_HEADER: usize = 0x18;
    let u32_at = |b: &[u8], at: usize| {
        b.get(at..at + 4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
    };
    let u64_at = |b: &[u8], at: usize| {
        b.get(at..at + 8)
            .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
    };
    // Where the DXIL part's data lies in the container.
    let Some(part_at) = Container::parse(container).ok().and_then(|c| {
        c.part(FourCC::DXIL)
            .map(|p| p.data.as_ptr() as usize - container.as_ptr() as usize)
    }) else {
        return 0;
    };
    let mut changed = 0;
    let part = &container[part_at..];
    if part.get(XDAT..XDAT + 4) != Some(b"XDAT".as_slice()) {
        return 0;
    }
    let count = u32_at(part, XDAT + 4).unwrap_or(0).min(64) as usize;
    let mut blobs = Vec::new();
    for i in 0..count {
        let at = XDAT + 12 + 12 * i;
        if u32_at(part, at) == Some(NATIVE)
            && let (Some(offset), Some(size)) = (u32_at(part, at + 4), u32_at(part, at + 8))
        {
            blobs.push((part_at + offset as usize, size as usize));
        }
    }
    for (at, size) in blobs {
        let Some(blob) = container.get(at..at + size) else {
            continue;
        };
        if blob.get(0..4) != Some(b"XBCH".as_slice()) {
            continue;
        }
        let (Some(packed), Some(unpacked)) = (u64_at(blob, 8), u64_at(blob, 16)) else {
            continue;
        };
        let (packed, unpacked) = (packed as usize, unpacked as usize);
        if unpacked > 16 << 20 || XBCH_HEADER + packed > size {
            continue;
        }
        let Some(mut code) = inflate(&blob[XBCH_HEADER..XBCH_HEADER + packed], unpacked) else {
            continue;
        };
        // The programs in the inflated blob, each patched where its code lies.
        let mut words = Vec::new();
        if let Ok(programs) = jaxe_shader::native_programs(&rebuilt(blob, &code)) {
            for p in programs
                .iter()
                .filter(|p| matches!(p.stage, HwStage::Ps | HwStage::Cs))
            {
                let found = clamps(&p.code);
                if found.is_empty() || p.code.len() < 16 {
                    continue;
                }
                if let Some(start) = code
                    .windows(p.code.len())
                    .position(|w| w == p.code.as_slice())
                {
                    words.extend(found.into_iter().map(|(o, w)| (start + o, w)));
                }
            }
        }
        if words.is_empty() {
            continue;
        }
        for &(o, w) in &words {
            code[o..o + 4].copy_from_slice(&w.to_le_bytes());
        }
        let mut stream = vec![0u8; zlib_rs::compress_bound(code.len())];
        let (stream, rc) =
            zlib_rs::compress_slice(&mut stream, &code, zlib_rs::DeflateConfig::new(9));
        if rc != zlib_rs::ReturnCode::Ok || XBCH_HEADER + stream.len() > size {
            tracing::warn!(
                new = stream.len(),
                slot = size,
                "depth of field: a program's code did not fit its slot again; left as it was"
            );
            continue;
        }
        let blob = &mut container[at..at + size];
        blob[8..16].copy_from_slice(&(stream.len() as u64).to_le_bytes());
        blob[XBCH_HEADER..XBCH_HEADER + stream.len()].copy_from_slice(stream);
        blob[XBCH_HEADER + stream.len()..].fill(0);
        changed += words.len() / 3;
    }
    changed
}

/// A `DXIL` part's data holding one native entry with `code` as its program blob (for reading its programs
/// with the shader crate's own reader): the `XDAT` header and an `XBCH` blob whose stream stores `code`.
fn rebuilt(blob: &[u8], code: &[u8]) -> Vec<u8> {
    let mut stream = vec![0u8; zlib_rs::compress_bound(code.len())];
    let (stream, _) = zlib_rs::compress_slice(&mut stream, code, zlib_rs::DeflateConfig::new(1));
    let mut x = blob[..0x18].to_vec();
    x[8..16].copy_from_slice(&(stream.len() as u64).to_le_bytes());
    x.extend_from_slice(stream);
    let mut part = vec![0u8; 0x18];
    part.extend_from_slice(b"XDAT");
    part.extend_from_slice(&1u32.to_le_bytes());
    part.extend_from_slice(&0u32.to_le_bytes());
    let entry_end = part.len() + 12;
    part.extend_from_slice(&0x0du32.to_le_bytes());
    part.extend_from_slice(&(entry_end as u32).to_le_bytes());
    part.extend_from_slice(&(x.len() as u32).to_le_bytes());
    part.extend_from_slice(&x);
    part
}

/// A zlib stream inflated to exactly `expected` bytes.
fn inflate(stream: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; expected];
    let (got, rc) = zlib_rs::decompress_slice(&mut out, stream, zlib_rs::InflateConfig::default());
    (rc == zlib_rs::ReturnCode::Ok && got.len() == expected).then_some(out)
}

/// The title's programs that work out or use a circle of confusion, by the name of their container
/// ([`crate::pipeline`]'s hash; the containers carry no names): its depth of field passes, the colour copies
/// that store the circle beside the colour, and the temporal resolves that weigh by it.
const PROGRAMS: [&str; 23] = [
    "03c01507703d7449", // DepthOfField: CS_MainBlur
    "0e0a8a266fe79a4a", // CS_SkipComposite
    "291822a279c07067", // CS_DOF2TileClassificationDownsample8x8
    "2b17036bf3a1d615", // CS_TileClassificationNeighborhood3x3
    "2d6aa72e59ad512f", // CS_PrefilterBoundaryColorFullRes
    "317f9d22d946ff2e", // CS_TileClassificationDownsample8x8
    "3e899614f7e93280", // CS_SkipPrefilterColor
    "445c61b3089eb8f0", // CS_TileClassificationNeighborhoodBoundaryWithLookingGlassMask
    "44fdeb707f882b7d", // CS_PrefilterBoundaryColor
    "4786c6423491f17d", // PS_CopyColorAndCoC
    "625d0224090f4914", // CS_PrefilterColor
    "6aa0d2e1c65940f3", // CS_TileClassificationDownsample3x3
    "71a05a51672e23a0", // CS_SimpleMainBlur
    "83d6b67393c1aa6d", // TAA: CS_SceneColorTemporalResolveDOFAware
    "857144d087e8dbcb", // TAA: CS_SceneColorTemporalResolveWithLumaDOFAware
    "8bdf68156179f2a0", // CS_Composite
    "b2b1ea29bc3987db", // TAA: CS_SceneColorTemporalResolveDualOutputWithLumaDOFAware
    "c89f7bd38af4f529", // TAA: CS_SceneColorTemporalResolveDualOutputDOFAware
    "e080e6a7cfb63a5b", // CS_ResetIndirectArgsBuffer
    "eeed5064d5ad1c77", // CS_PrefilterColorFullRes
    "f83f0ca30c60c3ac", // CS_TileClassificationNeighborhood3x3WithLookingGlassMask
    "f8a6133bfedc5759", // CS_TileClassificationNeighborhoodBoundary
    "f987c56098b9faff", // PS_DownsampleColorAndCoC
];

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn the_circle_of_confusion_clamps_become_zero() {
        // `s_mov_b32 s8, -23.0` ; `v_med3_f32 v1, v2, s8, 23.0` ; `v_med3_f32 v7, v7, 0, 23.0` ;
        // one from s9, which holds no -23.0, left alone ; s_endpgm.
        let code = bytes(&[
            0xbe88_03ff,
            0xc1b8_0000,
            0xd557_0001,
            0x03fc_1102,
            0x41b8_0000,
            0xd557_0007,
            0x03fd_0107,
            0x41b8_0000,
            0xd557_0002,
            0x03fc_1302,
            0x41b8_0000,
            0xbf81_0000,
        ]);
        assert_eq!(
            clamps(&code),
            [
                (8, 0x7e02_0280),
                (12, NOP),
                (16, NOP),
                (20, 0x7e0e_0280),
                (24, NOP),
                (28, NOP)
            ]
        );
    }

    #[test]
    fn the_list_is_of_program_names() {
        assert!(
            PROGRAMS
                .iter()
                .all(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        );
    }

    /// On dumped containers (`JAXE_DOF_TEST=<folder>`): each repacked, read back by the shader crate's own
    /// reader, and no clamp left where some were.
    #[test]
    fn dumped_containers_repack() {
        let Some(dir) = std::env::var_os("JAXE_DOF_TEST") else {
            return;
        };
        let mut total = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let mut bytes = std::fs::read(&path).unwrap();
            let before: usize = programs(&bytes).iter().map(|c| clamps(c).len() / 3).sum();
            let changed = repack(&mut bytes);
            let after: usize = programs(&bytes).iter().map(|c| clamps(c).len() / 3).sum();
            println!(
                "{} clamps {before} changed {changed} left {after}",
                path.file_name().unwrap().to_string_lossy()
            );
            assert_eq!(after, before - changed);
            assert_eq!(changed, before, "every clamp found was zeroed");
            total += changed;
        }
        assert!(total > 0);
    }

    fn programs(bytes: &[u8]) -> Vec<Vec<u8>> {
        let c = Container::parse(bytes).unwrap();
        jaxe_shader::native_programs(c.part(FourCC::DXIL).unwrap().data)
            .unwrap()
            .into_iter()
            .map(|p| p.code)
            .collect()
    }
}
