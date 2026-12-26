//! Compute pipelines actually dispatched during the opening world scene, plus
//! any compute pipeline whose on-demand load waited >= 50 ms
//! (ported from a fork of this layer, GPL-3.0-or-later).
//!
//! With no recorded opening the default is lazy. Polaris also has a short
//! list of slow compute shaders. Once a run passes 600 presented frames after entering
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
    if polaris {
        keys.extend(POLARIS_COMPUTE.lines().map(|hash| {
            super::make::key_of(std::iter::once(("compute", hash)), None)
        }));
    }
    if !keys.is_empty() && let Ok(slow) = fs::read_to_string(dir.join(SLOW_FILE)) {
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
        let polaris = crate::barriers::legacy::enabled();
        let keys = known_compute(&dir, polaris);
        if !keys.is_empty() {
            tracing::info!(
                polaris,
                opening_compute = keys.len(),
                "startup: lazy compute preload active (preloading observed opening + slow compute PSOs; JAXE_LAZY_COMPUTE=0 to preload all)"
            );
        } else {
            tracing::info!(
                "startup: no opening compute cache yet; all compute pipelines lazy by default (JAXE_LAZY_COMPUTE=0 to preload all)"
            );
        }
        keys
    });
    // Always return Some, even when empty: an empty set means "nothing known used yet",
    // which makes every compute pipeline lazy by default. This prevents the multi-hour
    // cold-compile of 80,000+ compute pipelines that are never dispatched.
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
    fn polaris_preloads_slow_compute_even_before_the_first_complete_opening() {
        let dir = std::env::temp_dir().join(format!("jaxe-polaris-opening-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let slow = "a".repeat(32);
        fs::write(dir.join(SLOW_FILE), format!("{slow}\nbad key\n")).unwrap();
        assert!(known_compute(&dir, false).is_empty());
        let keys = known_compute(&dir, true);
        assert!(keys.contains(&slow));
        assert!(keys.contains("eb825d471e5fb4eac962b6584eeaa8ad"));
        assert_eq!(keys.len(), POLARIS_COMPUTE.lines().count() + 1);
        let opening = "b".repeat(32);
        write(&dir.join(DIRECTORY), vec![opening.clone()]).unwrap();
        assert_eq!(known_compute(&dir, false), HashSet::from([slow, opening]));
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
