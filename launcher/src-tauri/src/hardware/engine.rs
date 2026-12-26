//! Which engine the settings pick, and which of the newer settings it knows: some rows can only be used with it.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use regex::bytes::Regex;
use serde::Serialize;

use crate::ctx::Ctx;
use crate::launch::Run;
use crate::settings::Settings;
use crate::start::select_engine;

/// The setting `lens_flare_intensity` of the game.
pub const FLARE: &str = "lens_flare_intensity";
/// The switches of the lens effects.
pub const LENS: &str = "JAXE_STARBURST";

/// What the rows look at.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Selected {
    /// The older engine for RX 6000 cards runs: `Test-OldEngine`.
    pub old: bool,
    pub lens: bool,
    pub flare: bool,
}

pub fn selected(ctx: &Ctx) -> Selected {
    selected_by(ctx, &ctx.settings())
}

/// The engine that these settings would start.
pub fn selected_by(ctx: &Ctx, settings: &Settings) -> Selected {
    let hardware = ctx.machine.for_rules(settings);
    let engine = select_engine(&ctx.install, &hardware, settings, Run::Preview);
    Selected {
        old: engine == ctx.install.rx6000_engine(),
        lens: knows(&engine, LENS),
        flare: knows(&engine, FLARE),
    }
}

/// A file as it was scanned: its size and time tell whether it still is the same.
type Scanned = ((u64, SystemTime), [bool; 2]);

/// `Test-FlareEngine`: whether the engine's file has the name of a setting, `FLARE` or `LENS`. Engines can be replaced
/// independently, so the file itself is looked at, once for each version of it, without running it.
pub fn knows(engine: &Path, name: &str) -> bool {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Scanned>>> = OnceLock::new();
    let look = || -> io::Result<bool> {
        let meta = fs::metadata(engine)?;
        let stamp = (meta.len(), meta.modified()?);
        let mut seen = SEEN
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let found = match seen.get(engine) {
            Some((old, found)) if *old == stamp => *found,
            _ => {
                let found = scan(File::open(engine)?)?;
                seen.insert(engine.to_owned(), (stamp, found));
                found
            }
        };
        Ok(found[usize::from(name == LENS)])
    };
    look().unwrap_or(false)
}

/// Reads in blocks that overlap, so that a name across two of them is found too.
fn scan(mut file: impl Read) -> io::Result<[bool; 2]> {
    static NAMES: OnceLock<Regex> = OnceLock::new();
    let names =
        NAMES.get_or_init(|| Regex::new(&format!("({FLARE})|({LENS})")).expect("a valid pattern"));
    const BLOCK: usize = 1 << 20;
    let overlap = FLARE.len().max(LENS.len()) - 1;
    let mut buffer = vec![0; BLOCK + overlap];
    let mut found = [false; 2];
    let mut kept = 0;
    loop {
        let read = file.read(&mut buffer[kept..])?;
        if read == 0 || found == [true; 2] {
            return Ok(found);
        }
        let filled = kept + read;
        for hit in names.captures_iter(&buffer[..filled]) {
            found[usize::from(hit.get(2).is_some())] = true;
        }
        kept = overlap.min(filled);
        buffer.copy_within(filled - kept..filled, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    /// Gives a few bytes at a time, as a slow drive may.
    struct Pieces<'a>(&'a [u8], usize);

    impl Read for Pieces<'_> {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            let end = self.1.min(self.0.len()).min(to.len());
            let (piece, rest) = self.0.split_at(end);
            to[..end].copy_from_slice(piece);
            self.0 = rest;
            Ok(end)
        }
    }

    #[test]
    fn a_name_across_two_blocks_is_found() {
        let mut bytes = vec![b'x'; (1 << 20) - 5];
        bytes.extend(FLARE.as_bytes());
        for size in [7, 1 << 20, usize::MAX] {
            assert_eq!(scan(Pieces(&bytes, size)).unwrap(), [true, false], "{size}");
        }
        assert_eq!(scan(&b"JAXE_STARBURS lens_flare"[..]).unwrap(), [false; 2]);
    }

    #[test]
    fn a_replaced_engine_is_looked_at_again() {
        let test = testing::ctx("engine-scan");
        let engine = test.file("jaxe/bin/jaxe.exe", "MZ");
        assert!(!knows(&engine, LENS));
        test.file("jaxe/bin/jaxe.exe", format!("MZ {LENS} {FLARE}"));
        assert!(knows(&engine, LENS) && knows(&engine, FLARE));
        assert!(!knows(&engine.with_file_name("none.exe"), LENS));
    }
}
