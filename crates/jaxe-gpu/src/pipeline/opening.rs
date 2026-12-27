//! Compute pipelines actually dispatched during the opening world scene, plus
//! any compute pipeline whose on-demand load waited >= 50 ms
//! (ported from a fork of this layer, GPL-3.0-or-later).
//!
//! With no recorded opening, preload only known slow shaders. Polaris has
//! an additional list. Once a run passes 600 presented frames after entering
//! the world, the set of dispatched compute keys is saved atomically; later
//! runs only eagerly load those opening compute pipelines plus any compute
//! pipeline previously measured slow (>= 50 ms), avoiding RAM and startup time
//! for compute PSOs never dispatched in a session.
//! Set `JAXE_LAZY_COMPUTE=0` to disable and eagerly preload all compute PSOs.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const DIRECTORY: &str = "opening-compute-v1";
const SLOW_FILE: &str = "slow-compute-keys.txt";

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("JAXE_LAZY_COMPUTE").is_none_or(|v| v != "0"))
}

fn read(dir: &Path) -> HashSet<String> {
    let mut keys = HashSet::new();
    let Ok(files) = fs::read_dir(dir) else {
        return keys;
    };
    for file in files.flatten() {
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("keys") {
            continue;
        }
        let Ok(body) = fs::read_to_string(&path) else {
            continue;
        };
        let digest = blake3::hash(body.as_bytes()).to_hex();
        if path.file_stem().and_then(|stem| stem.to_str()) == Some(digest.as_str())
            && body
                .lines()
                .all(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            keys.extend(body.lines().map(str::to_owned));
        }
    }
    keys
}

// Compute shader IDs with measured long title-thread waits during world
// entry and the Polaris flight. Match only pipelines the title creates or
// has listed. A different shader permutation cannot inherit a stale key.
const POLARIS_COMPUTE: &str = include_str!("polaris-compute.txt");

fn known_compute(dir: &Path, polaris: bool) -> HashSet<String> {
    let mut keys = read(&dir.join(DIRECTORY));
    // Two consecutive first-install waits (21,901 and 20,024 ms, #32).
    // Only the exact compute shaders can match. No shader is synthesized or
    // requested until the title creates it or the cache supplies a record.
    let key = |hash| super::make::key_of(std::iter::once(("compute", hash)), None);
    keys.extend(["0a12de46c4d5db08", "d1934235b4c1a802"].into_iter().map(key));
    if polaris {
        keys.extend(POLARIS_COMPUTE.lines().map(key));
    }
    // A long wait can precede the first complete opening by hundreds of
    // frames. Its independently persisted key is already useful on restart.
    if let Ok(slow) = fs::read_to_string(dir.join(SLOW_FILE)) {
        keys.extend(
            slow.lines()
                .filter(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned),
        );
    }
    keys
}

pub(super) fn previous() -> Option<&'static HashSet<String>> {
    if !enabled() {
        return None;
    }
    static KEYS: OnceLock<HashSet<String>> = OnceLock::new();
    let dir = super::blobs::dir()?;
    let keys = KEYS.get_or_init(|| {
        let polaris = jaxe_shader::emit::ray_misses();
        let keys = known_compute(&dir, polaris);
        tracing::info!(
            polaris,
            opening_compute = keys.len(),
            "startup: lazy compute preload active (preloading observed opening + slow compute PSOs; JAXE_LAZY_COMPUTE=0 to preload all)"
        );
        keys
    });
    Some(keys)
}

fn write(dir: &Path, mut keys: Vec<String>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    keys.sort_unstable();
    keys.dedup();
    let body = keys.join("\n");
    let digest = blake3::hash(body.as_bytes()).to_hex();
    let tmp = dir.join(format!("{digest}.{}.tmp", std::process::id()));
    fs::write(&tmp, body)?;
    fs::rename(tmp, dir.join(format!("{digest}.keys")))
}

pub(super) fn record(keys: Vec<String>) {
    if !enabled() {
        return;
    }
    let Some(dir) = super::blobs::dir() else {
        return;
    };
    if keys.is_empty() || previous().is_some_and(|known| keys.iter().all(|key| known.contains(key)))
    {
        return;
    }
    let compute = keys.len();
    match write(&dir.join(DIRECTORY), keys) {
        Ok(()) => tracing::info!(
            compute,
            "startup: saved compute pipelines used in the opening scene"
        ),
        Err(error) => {
            tracing::warn!(%error, "startup: could not save the opening scene's compute pipelines")
        }
    }
}

static FRESH_SLOW: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub(super) fn note_slow(key: &str) {
    if previous().is_some_and(|known| !known.contains(key)) {
        FRESH_SLOW
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(key.to_owned());
    }
}

pub(super) fn slow_waiting() -> bool {
    !FRESH_SLOW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

pub(super) fn save_slow() {
    let Some(dir) = super::blobs::dir() else {
        return;
    };
    let mut keys = std::mem::take(&mut *FRESH_SLOW.lock().unwrap_or_else(|e| e.into_inner()));
    if keys.is_empty() {
        return;
    }
    keys.sort_unstable();
    keys.dedup();
    let batch = format!("\n{}\n", keys.join("\n"));
    let result = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(SLOW_FILE))
        .and_then(|mut file| file.write_all(batch.as_bytes()));
    if let Err(error) = result {
        FRESH_SLOW
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(keys);
        tracing::warn!(%error, "could not save slow compute pipeline keys");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_compute_survives_an_incomplete_opening_on_native_and_polaris() {
        let dir = std::env::temp_dir().join(format!("jaxe-polaris-opening-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut expected = HashSet::from([
            "dd53f91a785cab219aa59e528815667e".to_owned(),
            "0002de32eb160820dc1658b25b67dd56".to_owned(),
        ]);
        assert_eq!(known_compute(&dir, false), expected);
        let slow = "a".repeat(32);
        fs::write(dir.join(SLOW_FILE), format!("{slow}\nbad key\n")).unwrap();
        expected.insert(slow.clone());
        assert_eq!(known_compute(&dir, false), expected);
        let keys = known_compute(&dir, true);
        assert!(keys.contains(&slow));
        assert!(keys.contains("eb825d471e5fb4eac962b6584eeaa8ad"));
        assert_eq!(keys.len(), POLARIS_COMPUTE.lines().count() + expected.len());
        let opening = "b".repeat(32);
        write(&dir.join(DIRECTORY), vec![opening.clone()]).unwrap();
        expected.insert(opening);
        assert_eq!(known_compute(&dir, false), expected);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_complete_openings_and_ignores_interrupted_recording() {
        let dir = std::env::temp_dir().join(format!("jaxe-opening-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        fs::write(dir.join("unfinished.tmp"), &a).unwrap();
        fs::write(dir.join("damaged.keys"), &b).unwrap();
        assert!(read(&dir).is_empty());
        write(&dir, vec![a.clone()]).unwrap();
        write(&dir, vec![b.clone()]).unwrap();
        assert_eq!(read(&dir), HashSet::from([a, b]));
        fs::remove_dir_all(dir).unwrap();
    }
}
