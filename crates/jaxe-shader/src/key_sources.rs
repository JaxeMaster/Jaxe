//! Upstream texts that the translation cache key ([`crate::sources`]) keeps
//! for translator files changed here in ways that leave every translation
//! as it was, so that the translations a jaxe v2026.12.07.1 release
//! cached stay good and nobody's cache is translated again for them.
//!
//! An entry stands in for its file only while the file is, byte for byte,
//! the version that was checked (`ours`, FNV-1a 64 of its text). Any other
//! change to the file, here or in a later upstream release, keys
//! translations by the file's own text again, as upstream does; an entry
//! left behind then does nothing, and `entries_match_their_files` fails
//! to say it can go.
//!
//! Checked 2026-12-06 for upstream 17f7c2f, 2c7209f, 841b670, 5da0942 and
//! 5ed69ae (CPU time of the translator) on v2026.12.06.15: every program
//! of the title's `shaders.rpf` (26,084) translated by the release and by
//! this build (`jaxe translate` with `JAXE_EMIT_DUMP`), the 25,692 files
//! emitted byte-identical. `lib.rs`: only [`crate::sources`] changed.
//!
//! Checked again 2026-12-07 after the rebase to v2026.12.07.1, with the
//! min/max bits (1024, 2048) of `JAXE_SHADER_OPT` added: with the variable
//! unset, the release and this build translated `shaders.rpf` to the same
//! 25,692 files, byte for byte.
//!
//! Rechecked the emit/mod.rs and emit/lower.rs translation input reuse
//! against 0761896. All 25,692 emitted files were byte identical.

/// A file's upstream text, kept for the key while the file is `ours`.
struct Kept {
    path: &'static str,
    ours: u64,
    upstream: &'static str,
    /// FNV-1a 64 of `upstream` (checked by the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    upstream_fnv: u64,
}

const KEPT: &[Kept] = &[
    // Fog reconstruction changes only four code rules (feed_code). Packed
    // coordinates key the writer and both readers via fog_fix::feed. The
    // unchanged unsigned-view list carries their slots through the cache.
    // JAXE_AMD_LOD_FIX selects exact code ranges in emit/by_hash.rs.
    // feed_code keys those ranges for both normal and quad-mask translations.
    // emit/mod.rs re-exports the log query, lib.rs adds the switch to a test.
    // The probe variants key their sources and selected passes in
    // rules_for. Ordinary translations retain the v2026.12.20.1 fingerprint.
    Kept {
        path: "emit/bitcode/opt.rs",
        ours: 0xf05c75ad3efd9df8,
        upstream: include_str!("../key-sources/v2026.12.20.1/emit/bitcode/opt.rs.txt"),
        upstream_fnv: 0x04338ce8b84ce098,
    },
    Kept {
        path: "emit/bitcode/tree.rs",
        ours: 0x14df2f42f603f7fc,
        upstream: include_str!("../key-sources/v2026.12.20.1/emit/bitcode/tree.rs.txt"),
        upstream_fnv: 0x048e83602944f66f,
    },
    // Preserve the RX 6000 guard in the v2026.12.22.3 baseline below.
    Kept {
        path: "emit/bitcode/pairs.rs",
        ours: 0x4ec22beaaec11e20,
        upstream: include_str!("../key-sources/v2026.12.14.1/emit/bitcode/pairs.rs.txt"),
        upstream_fnv: 0xcdf1daf6711d467d,
    },
    // 2026-12-18: heat haze off (`JAXE_HEAT_HAZE=0`, `native::heathaze`). With the switch unset no program's
    // code changes; with it set, only the patched programs key apart (`by_hash::rules_for`). So every player's
    // cache stays good across the update.
    // 2026-12-20: full-size reflections use the same per-program key. rules_for
    // includes the selected code, LDS sizes and wave rules. Normal mode is unchanged.
    // The local shadow atlas selection only changes the stores named in LIT_SHADOW_BYTES.
    // Tag 20 includes those offsets when enabled. The original RX pack keeps its old keys.
    Kept {
        path: "native.rs",
        ours: 0x53209c685b270378,
        upstream: include_str!("../key-sources/v2026.12.18.7/native.rs.txt"),
        upstream_fnv: 0xb95622a16e5d0c34,
    },
    // NVIDIA 4 GB uses the existing per-program keys for lane pairing, stripped
    // halves and feed_code. Neither the host selector nor tests alter other programs.
    // RX 6000 quad edges and glass optimization: rules_for includes each
    // trial's source only for selected programs.
    Kept {
        // feed_code keys both sun tile edits when JAXE_SUN_TILE_PACK is active.
        path: "emit/by_hash.rs",
        // rules_for tags WaveWide and the optional per-sample glare filter.
        ours: 0xd0ad5f48cb8fb7a0,
        upstream: include_str!("../key-sources/v2026.12.18.7/emit/by_hash.rs.txt"),
        upstream_fnv: 0xab75c522e3a21219,
    },
    // Keep the original key for unchanged translations after DexterZoo's jump fix.
    Kept {
        path: "structure.rs",
        ours: 0x967c4ddac6157362,
        upstream: include_str!("../key-sources/v2026.12.22.2/structure.rs.txt"),
        upstream_fnv: 0xf00508108f8f8273,
    },
    // Compatibility uses the full texts plus mesh_emu.rs and bary.rs in sources().
    // Keep the native path's pre-Polaris inputs for unchanged translations.
    Kept {
        path: "emit/host.rs",
        ours: 0x3e4cc27f9d0ca136,
        upstream: include_str!("../key-sources/ea616ed/emit/host.rs.txt"),
        upstream_fnv: 0x234e6c087f14262f,
    },
    // Cube bypass changes both lower.rs and lib.rs. Use their current texts.
];

// These remaining native translator changes are guarded by shader_work().
// Keep the existing, byte-checked aliases only for the original path. Never
// hide an edit to a file participating in the optimized program's identity.
const WORK_FILES: &[&str] = &[
    "emit/bitcode/opt.rs",
    "structure.rs",
];

pub(crate) fn for_shader_work(path: &str, text: &'static str, work: bool) -> &'static str {
    if work && WORK_FILES.contains(&path) {
        text
    } else {
        keyed(path, text)
    }
}

/// The text the key takes for the file at `path` (under `src`), whose text
/// is `text`.
pub(crate) fn keyed(path: &str, text: &'static str) -> &'static str {
    KEPT.iter()
        .find(|k| k.path == path && fnv(text) == k.ours)
        .map_or(text, |k| k.upstream)
}

/// FNV-1a, 64 bits.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each entry's file is one of the key's, and is the version checked.
    #[test]
    fn entries_match_their_files() {
        for k in KEPT {
            let text = crate::OWN_SOURCES
                .iter()
                .find(|(path, _)| *path == k.path)
                .map(|&(_, text)| text);
            let text = text.unwrap_or_else(|| panic!("{}: not among the key's sources", k.path));
            assert_eq!(
                fnv(text),
                k.ours,
                "{}: changed since it was checked; drop its entry (see the module's notes)",
                k.path
            );
            assert_eq!(keyed(k.path, text), k.upstream);
        }
    }

    #[test]
    fn original_sources_keep_their_keys_and_work_passes_key_current_sources() {
        for &path in WORK_FILES {
            let item = KEPT.iter().find(|k| k.path == path).unwrap();
            let &(_, text) = crate::OWN_SOURCES.iter().find(|&&(p, _)| p == path).unwrap();
            assert_eq!(for_shader_work(path, text, false), item.upstream);
            assert_eq!(for_shader_work(path, text, true), text);
            assert_eq!(for_shader_work(path, "future edit", false), "future edit");
            assert_eq!(for_shader_work(path, "future edit", true), "future edit");
        }
    }

    /// The kept texts are whole (a damaged copy would change the key).
    #[test]
    fn upstream_texts_are_whole() {
        for k in KEPT {
            assert_eq!(fnv(k.upstream), k.upstream_fnv, "{}", k.path);
            if k.path != "emit/lower.rs" {
                assert!(!k.upstream.contains('\r'), "{}: line ends changed", k.path);
            }
        }
    }

    #[test]
    fn compatibility_mode_selection_always_keys_current_sources() {
        for path in ["lib.rs", "emit/mod.rs"] {
            let &(_, text) = crate::OWN_SOURCES.iter().find(|&&(p, _)| p == path).unwrap();
            for work in [false, true] {
                assert!(std::ptr::eq(for_shader_work(path, text, work), text));
            }
        }
    }

    /// A file that is not its entry's version keys by its own text.
    #[test]
    fn another_version_keys_by_its_own_text() {
        assert_eq!(keyed("ir.rs", "fn x() {}"), "fn x() {}");
        assert_eq!(
            keyed("bvh.rs", crate::OWN_SOURCES[0].1),
            crate::OWN_SOURCES[0].1
        );
    }

    #[test]
    fn native_and_polaris_keys_preserve_polaris_entries_and_update_lower_and_lib() {
        let native = crate::compute_sources(false, false);
        let polaris = crate::compute_sources(true, false);
        assert_eq!(native.len(), crate::OWN_SOURCES.len());
        assert_eq!(polaris.len(), crate::OWN_SOURCES.len() + 2);
        assert_eq!(polaris[crate::OWN_SOURCES.len()], include_str!("emit/mesh_emu.rs"));
        assert_eq!(*polaris.last().unwrap(), include_str!("emit/bary.rs"));

        for path in ["emit/host.rs", "structure.rs"] {
            let idx = crate::OWN_SOURCES.iter().position(|(p, _)| *p == path).unwrap();
            let raw = crate::OWN_SOURCES[idx].1;
            let k = KEPT.iter().find(|k| k.path == path).unwrap();
            assert_eq!(native[idx], k.upstream, "native must keep pre-Polaris alias for {path}");
            assert_eq!(polaris[idx], raw, "polaris must hash current source for {path}");
        }

        for path in ["emit/lower.rs", "lib.rs"] {
            let idx = crate::OWN_SOURCES.iter().position(|(p, _)| *p == path).unwrap();
            let raw = crate::OWN_SOURCES[idx].1;
            assert!(KEPT.iter().all(|k| k.path != path), "{path} must not remain in KEPT");
            assert_eq!(native[idx], raw, "native must key updated {path}");
            assert_eq!(polaris[idx], raw, "polaris must key updated {path}");
        }
    }

    /// With `JAXE_KEY_SOURCES_DUMP=<file>`: writes what the key hashes of
    /// the sources (each text's length, little-endian u64, then the text,
    /// as `jaxe-gpu` `shader_cache` hashes them), to compare with the
    /// upstream release's files.
    #[test]
    #[ignore]
    fn dump_keyed_sources() {
        let Some(path) = std::env::var_os("JAXE_KEY_SOURCES_DUMP") else {
            return;
        };
        let mut out = Vec::new();
        for text in crate::sources() {
            out.extend_from_slice(&(text.len() as u64).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        std::fs::write(path, out).unwrap();
    }
}

#[cfg(test)]
mod every_translator_file {
    /// Every file of the translator is in the cache key ([`crate::sources`]): a translator
    /// file left out would serve stale translations after a change to it. Not listed, and
    /// keyed otherwise: `key_sources.rs` (it makes the key), and the data tables by program
    /// hash under `emit/by_hash/` and `emit/sites/`, plus the probe-specific sources in each program's own key
    /// ([`crate::emit::rules_for`]).
    #[test]
    fn every_translator_file_is_keyed() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        let mut dirs = vec![src.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(
                        path.strip_prefix(&src)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        // The road pass is included directly in the road program's rules_for hash.
        let tables = |f: &str| f.starts_with("emit/by_hash/") || f.starts_with("emit/sites/")
            || f == "emit/bitcode/opt/ped_search.rs"
            || f == "emit/bitcode/opt/road.rs"
            || matches!(f, "emit/mesh_emu.rs" | "emit/bary.rs"); // Emulation-only inputs in sources()
        let missing: Vec<_> = files
            .iter()
            .filter(|f| {
                f.as_str() != "key_sources.rs"
                    && !tables(f)
                    && !crate::OWN_SOURCES
                        .iter()
                        .chain(crate::PROBE_SOURCES)
                        .any(|(p, _)| p == f)
            })
            .collect();
        assert!(
            missing.is_empty(),
            "translator files not in the cache key (OWN_SOURCES): {missing:?}"
        );
    }
}
