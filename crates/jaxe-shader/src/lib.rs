//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
mod key_sources;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) static DIRECT_CUBE_BYPASS_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static CUBE_DIRECTION_FALLBACK_HITS: AtomicU64 = AtomicU64::new(0);

/// `(bypassed, fallback)` counts for cube-direction lowering since process start.
pub fn cube_bypass_counts() -> (u64, u64) {
    (
        DIRECT_CUBE_BYPASS_HITS.load(Ordering::Relaxed),
        CUBE_DIRECTION_FALLBACK_HITS.load(Ordering::Relaxed),
    )
}

pub(crate) fn compute_sources(polaris: bool, work: bool) -> Vec<&'static str> {
    if polaris {
        OWN_SOURCES
            .iter()
            .map(|&(_, text)| text)
            .chain([include_str!("emit/mesh_emu.rs"), include_str!("emit/bary.rs")])
            .collect()
    } else {
        OWN_SOURCES
            .iter()
            .map(|&(path, text)| key_sources::for_shader_work(path, text, work))
            .collect()
    }
}

/// The translator's own sources, by which translations kept on disk tell
/// whether this translator made them (`jaxe-gpu` `shader_cache`): a
/// rebuild that changed no file here keeps them (the fork jaxe-amd,
/// 4436f8f1). Every source file of the crate but the data files of the
/// rules by hash (`emit/by_hash/*.rs` and `emit/sites/table.rs`, the
/// tables read by the code of `emit::by_hash` and `emit::sites`) and the probe files. Each
/// translation is kept by what of them applies to its program instead
/// ([`emit::rules_for`]).
///
/// A file whose changes leave every translation as it was keeps the
/// upstream release's text here ([`key_sources`]), so that a translation
/// cache made by that release stays good.
pub fn sources() -> &'static [&'static str] {
    let work = emit::shader_work();
    // The compatibility backend has its own identity, including every
    // translator source without the native backend's compatibility aliases.
    if emit::compatibility() != 0 {
        static POLARIS_SOURCES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
        return POLARIS_SOURCES.get_or_init(|| compute_sources(true, work));
    }
    static SOURCES: [std::sync::OnceLock<Vec<&'static str>>; 2] =
        [const { std::sync::OnceLock::new() }; 2];
    SOURCES[usize::from(work)].get_or_init(|| compute_sources(false, work))
}

/// The translator's own sources ([`sources`]), by path.
// Only a probe using the extra passes depends on these files. Hash their
// contents with its rule in emit::by_hash::rules_for.
const PROBE_SOURCES: &[(&str, &str)] = &[
    (
        "emit/bitcode/opt/place.rs",
        include_str!("emit/bitcode/opt/place.rs"),
    ),
    ("emit/sampler_feedback.rs", include_str!("emit/sampler_feedback.rs")),
    ("emit/probe.rs", include_str!("emit/probe.rs")),
];

const OWN_SOURCES: &[(&str, &str)] = &[
    ("bvh.rs", include_str!("bvh.rs")),
    ("dxbc.rs", include_str!("dxbc.rs")),
    ("dxil.rs", include_str!("dxil.rs")),
    ("emit/alike.rs", include_str!("emit/alike.rs")),
    ("emit/rdna4.rs", include_str!("emit/rdna4.rs")),
    ("emit/bitcode.rs", include_str!("emit/bitcode.rs")),
    (
        "emit/bitcode/fastfp.rs",
        include_str!("emit/bitcode/fastfp.rs"),
    ),
    ("emit/bitcode/opt.rs", include_str!("emit/bitcode/opt.rs")),
    (
        "emit/bitcode/opt_old.rs",
        include_str!("emit/bitcode/opt_old.rs"),
    ),
    (
        "emit/bitcode/pairs.rs",
        include_str!("emit/bitcode/pairs.rs"),
    ),
    ("emit/bitcode/tree.rs", include_str!("emit/bitcode/tree.rs")),
    (
        "emit/bitcode/uniform.rs",
        include_str!("emit/bitcode/uniform.rs"),
    ),
    ("emit/by_hash.rs", include_str!("emit/by_hash.rs")),
    ("emit/container.rs", include_str!("emit/container.rs")),
    ("emit/counted.rs", include_str!("emit/counted.rs")),
    ("emit/halves.rs", include_str!("emit/halves.rs")),
    ("emit/host.rs", include_str!("emit/host.rs")),
    ("emit/intersect.rs", include_str!("emit/intersect.rs")),
    ("emit/live_lanes.rs", include_str!("emit/live_lanes.rs")),
    ("emit/lower.rs", include_str!("emit/lower.rs")),
    ("emit/made.rs", include_str!("emit/made.rs")),
    ("emit/optics.rs", include_str!("emit/optics.rs")),
    ("emit/mod.rs", include_str!("emit/mod.rs")),
    ("emit/own_bits.rs", include_str!("emit/own_bits.rs")),
    ("emit/rect.rs", include_str!("emit/rect.rs")),
    ("emit/rayquery.rs", include_str!("emit/rayquery.rs")),
    ("emit/relay.rs", include_str!("emit/relay.rs")),
    ("emit/sampler.rs", include_str!("emit/sampler.rs")),
    ("emit/shader.rs", include_str!("emit/shader.rs")),
    ("emit/sites.rs", include_str!("emit/sites.rs")),
    ("emit/threading.rs", include_str!("emit/threading.rs")),
    ("emit/validator.rs", include_str!("emit/validator.rs")),
    ("emit/wave.rs", include_str!("emit/wave.rs")),
    ("gfx10/fields.rs", include_str!("gfx10/fields.rs")),
    ("gfx10/mod.rs", include_str!("gfx10/mod.rs")),
    ("gfx10/opcodes.rs", include_str!("gfx10/opcodes.rs")),
    ("gfx10/sp3.rs", include_str!("gfx10/sp3.rs")),
    ("io.rs", include_str!("io.rs")),
    ("ir.rs", include_str!("ir.rs")),
    ("lib.rs", include_str!("lib.rs")),
    ("native.rs", include_str!("native.rs")),
    ("resource.rs", include_str!("resource.rs")),
    ("spill.rs", include_str!("spill.rs")),
    ("structure.rs", include_str!("structure.rs")),
];

/// The switches the translation of a shader reads (`JAXE_...`): part of
/// what a kept translation was made with.
pub const SWITCHES: &[&str] = &[
    "JAXE_AMD_PLAIN_BRANCHES",
    "JAXE_BARRIER_FENCE",
    "JAXE_SHADER_WORK",
    "JAXE_BVH_FENCES",
    "JAXE_FAST_FP",
    "JAXE_HEAP_FIRST_LANE",
    "JAXE_RT_MIN_T",
    "JAXE_HEAP_NONUNIFORM",
    "JAXE_HOIST_LOOPS",
    "JAXE_JOIN_EDGES",
    "JAXE_REPEATED_TESTS",
    "JAXE_LOOP_FOLD",
    "JAXE_LOOP_REPORT",
    "JAXE_MESH_COUNTS",
    "JAXE_MESH_EDGE_FLAGS",
    "JAXE_MESH_WAVE32",
    "JAXE_AUTO_WAVE",
    "JAXE_NO_LIVE_QUADS",
    "JAXE_RX6000_LIVE_LANES",
    "JAXE_SHADER_LOOP_LIMIT",
    "JAXE_SHADER_NONUNIFORM_HELPER",
    "JAXE_SHADER_OPT",
    "JAXE_SMEM_VEC",
    "JAXE_SPLIT_JOINS",
    "JAXE_COHERENT_VIEWS",
    "JAXE_CUBE_BYPASS",
    "JAXE_RDNA_FLOAT",
    "JAXE_UNIFORM_LOADS",
    "JAXE_KILLS_GO_ON",
];

#[cfg(test)]
mod switches_tests {
    use std::collections::BTreeMap;

    /// Switches the translator reads that are keyed otherwise, by each program's own key
    /// ([`crate::emit::rules_for`] digests the rule values they pick).
    const KEYED_PER_PROGRAM: &[&str] = &[
        "JAXE_AMD_LOD_FIX",
        "JAXE_BLOOM_PRECISION",
        "JAXE_FOCUSED_FLARES",
        "JAXE_FOG_FIX",
        "JAXE_FOG_TILE_BOUNDS",
        "JAXE_GI_REFLECT_FIX",
        "JAXE_GLARE_PRECISION",
        "JAXE_HEAT_HAZE",
        "JAXE_LENS_GHOSTS",
        "JAXE_MASKED_GLARE",
        "JAXE_MESH_COMPUTE",
        "JAXE_PED_SKINNING_FIX",
        "JAXE_PROBE_OPT",
        "JAXE_RDNA3_WAXMAN",
        "JAXE_RDNA4",
        "JAXE_REFLECTION_RULES",
        "JAXE_ROAD_GRADIENTS",
        "JAXE_RX6000_GLASS_OPT",
        "JAXE_RX6000_QUAD_EDGES",
        "JAXE_SOFT_BLOOM",
        "JAXE_SOLID_CABLES",
        "JAXE_STARBURST",
        "JAXE_TINTED_GLASS_FIX",
        "JAXE_UNMASKED_GLARE",
    ];

    /// Switches the translator reads that change no translation: audits, the validator and
    /// the host pipeline check, the key's own dump.
    const NOT_TRANSLATION: &[&str] = &[
        "JAXE_AUDIT_DIR",
        "JAXE_AUDIT_MAX_WAVE",
        "JAXE_AUDIT_OUT",
        "JAXE_D3D12_DEBUG",
        "JAXE_DXIL",
        "JAXE_KEY_SOURCES_DUMP",
        "JAXE_TEST_CONTAINERS",
        "JAXE_TEST_GRAPHS",
        "JAXE_WARP",
    ];

    /// Every `"JAXE_..."` string written in the translator's sources, with how often.
    fn named() -> BTreeMap<String, usize> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut names = BTreeMap::new();
        let mut dirs = vec![src];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (at, _) in text.match_indices("\"JAXE_") {
                    let rest = &text[at + 1..];
                    let len = rest
                        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                        .unwrap_or(rest.len());
                    if len > "JAXE_".len() && rest[len..].starts_with('"') {
                        *names.entry(rest[..len].to_owned()).or_insert(0) += 1;
                    }
                }
            }
        }
        names
    }

    /// The shader cache keys on [`crate::SWITCHES`] (`jaxe-gpu` `shader_cache`): a switch
    /// that changes a translation and is missing there serves translations cached without
    /// it; an entry nothing reads only costs a key change when it is set.
    #[test]
    fn switches_are_what_the_translator_reads() {
        let named = named();
        let unkeyed: Vec<_> = named
            .keys()
            .map(String::as_str)
            .filter(|n| {
                !crate::SWITCHES.contains(n)
                    && !KEYED_PER_PROGRAM.contains(n)
                    && !NOT_TRANSLATION.contains(n)
            })
            .collect();
        assert!(
            unkeyed.is_empty(),
            "switches the translator reads, not in SWITCHES: {unkeyed:?}"
        );
        // Named once: only in SWITCHES itself.
        let unread: Vec<_> = crate::SWITCHES
            .iter()
            .filter(|n| named.get(**n).copied().unwrap_or(0) < 2)
            .collect();
        assert!(
            unread.is_empty(),
            "SWITCHES entries nothing reads: {unread:?}"
        );
    }
}
