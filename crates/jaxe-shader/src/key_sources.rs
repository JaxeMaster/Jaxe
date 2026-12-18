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
    Kept {
        path: "emit/bitcode.rs",
        ours: 0xb0e9070a33fda086,
        upstream: include_str!("../key-sources/v2026.12.14.1/emit/bitcode.rs.txt"),
        upstream_fnv: 0x8bd579a654de384a,
    },
    Kept {
        path: "emit/bitcode/pairs.rs",
        ours: 0x4ec22beaaec11e20,
        upstream: include_str!("../key-sources/v2026.12.14.1/emit/bitcode/pairs.rs.txt"),
        upstream_fnv: 0xcdf1daf6711d467d,
    },
    // 2026-12-18: heat haze off (`JAXE_HEAT_HAZE=0`, `native::heathaze`). With the switch unset no program's
    // code changes; with it set, only the patched programs key apart (`by_hash::rules_for`). So every player's
    // cache stays good across the update.
    Kept {
        path: "native.rs",
        ours: 0xa4754bda4ed3aaf0,
        upstream: include_str!("../key-sources/v2026.12.18.7/native.rs.txt"),
        upstream_fnv: 0xb95622a16e5d0c34,
    },
    Kept {
        path: "emit/by_hash.rs",
        ours: 0x5c5c70d7cd4c62d0,
        upstream: include_str!("../key-sources/v2026.12.18.7/emit/by_hash.rs.txt"),
        upstream_fnv: 0xab75c522e3a21219,
    },
    Kept {
        path: "lib.rs",
        ours: 0x3609d132227b8697,
        upstream: include_str!("../key-sources/v2026.12.18.7/lib.rs.txt"),
        upstream_fnv: 0x77589e7033032235,
    },
];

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

    /// A file that is not its entry's version keys by its own text.
    #[test]
    fn another_version_keys_by_its_own_text() {
        assert_eq!(keyed("ir.rs", "fn x() {}"), "fn x() {}");
        assert_eq!(
            keyed("bvh.rs", crate::OWN_SOURCES[0].1),
            crate::OWN_SOURCES[0].1
        );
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
    /// hash under `emit/by_hash/` and `emit/sites/`, digested in each program's own key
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
        let tables = |f: &str| f.starts_with("emit/by_hash/") || f.starts_with("emit/sites/");
        let missing: Vec<_> = files
            .iter()
            .filter(|f| {
                f.as_str() != "key_sources.rs"
                    && !tables(f)
                    && !crate::OWN_SOURCES.iter().any(|(p, _)| p == f)
            })
            .collect();
        assert!(
            missing.is_empty(),
            "translator files not in the cache key (OWN_SOURCES): {missing:?}"
        );
    }
}
