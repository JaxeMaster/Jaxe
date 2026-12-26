//! What saved settings of an earlier start belong to: the same engine, game, PC and save profile. Only a checksum of
//! that is kept, so the files say nothing about folders or names.

use std::fs;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};

use crate::schema::schema;
use crate::settings::Settings;

use super::linked::same;

/// The game's program: `FullName`, `Length` and `LastWriteTimeUtc.Ticks`.
pub fn game_file(path: &Path) -> io::Result<[String; 3]> {
    let meta = fs::metadata(path)?;
    let path = std::path::absolute(path)?;
    // Steps of 100 ns since the year 1.
    let changed = match meta.modified()?.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    let ticks = changed.div_euclid(100) + 621_355_968_000_000_000;
    Ok([
        path.to_string_lossy().into_owned(),
        meta.len().to_string(),
        ticks.to_string(),
    ])
}

/// The SHA-256 of the parts, joined as in `jaxe.ps1`.
pub fn digest<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let joined = parts.into_iter().collect::<Vec<_>>().join("\0");
    let hash = Sha256::digest(joined.as_bytes());
    hash.iter().map(|b| format!("{b:02X}")).collect()
}

/// A checksum of a file, not `unknown`.
pub fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `$value -in $choices[$key]`. A size for the streaming memory that was typed into `jaxe.ini` is one of its choices.
pub fn is_offered(settings: &Settings, key: &str, value: &str) -> bool {
    let list = schema().choices(key);
    let own = || {
        key == "StreamBudget"
            && settings.is(key, value)
            && value
                .strip_suffix(" MB")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    list.iter().any(|c| same(Some(c), Some(value))) || own()
}
