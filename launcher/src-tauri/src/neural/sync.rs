//! `Sync-NeuralFiles`: AMD-NR's shaders and models beside the engine. There are thousands of them, so pairs that were
//! compared once are only read again when the size or a time of either file changed. The list of those pairs never
//! names a file to copy, and never covers a DLL. Both launchers read and write it.

use std::collections::{HashMap, HashSet};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::files;
use crate::ui::{Done, Stop};

use super::packages::relative;
use super::place;

/// In `amdnr\`.
pub const CACHE: &str = ".jaxe-sync-v1";

/// 1970 in the 100 nanosecond steps since the year 1 that .NET counts in.
const EPOCH: i128 = 621_355_968_000_000_000;

fn ticks(time: io::Result<SystemTime>) -> io::Result<i128> {
    let time = time?;
    let nanos = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(0),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(0),
    };
    Ok(EPOCH + nanos.div_euclid(100))
}

/// `|created|written`
fn times(data: &Metadata) -> io::Result<String> {
    Ok(format!(
        "|{}|{}",
        ticks(data.created())?,
        ticks(data.modified())?
    ))
}

struct Work<'a> {
    known: &'a HashSet<String>,
    first: &'a dyn Fn() -> Done,
    verified: Vec<String>,
    hits: usize,
}

impl Work<'_> {
    /// Brings one file up to date.
    fn file(&mut self, name: &str, source: &Path, target: &Path, old: Option<&Metadata>) -> Done {
        let is_data = source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("spv") || e.eq_ignore_ascii_case("bin"));
        let new = fs::metadata(source)?;
        let stamp = format!("{name}|{}{}", new.len(), times(&new)?);
        let mut same = old.is_some_and(|o| o.len() == new.len());
        if same && is_data {
            let pair = format!("{stamp}{}", old.map_or(Ok(String::new()), times)?);
            if self.known.contains(&pair) {
                self.verified.push(pair);
                self.hits += 1;
                return Ok(());
            }
        }
        if same {
            same = files::sha256(source)? == files::sha256(target)?;
        }
        if !same {
            (self.first)()?;
            place::copy(source, target)?;
        }
        if is_data {
            let pair = format!("{stamp}{}", times(&fs::metadata(target)?)?);
            self.verified.push(pair);
        }
        Ok(())
    }
}

/// Returns the files that could not be brought up to date, with their targets: `place::update` knows what to do with
/// those that are open or read-only. An error means that a folder could not be read or made. `first` runs ahead of a
/// change.
pub fn run(
    from: &Path,
    bin: &Path,
    stop: &dyn Fn() -> bool,
    first: &dyn Fn() -> Done,
) -> Done<Vec<(PathBuf, PathBuf)>> {
    let cache = from.join(CACHE);
    let known: HashSet<String> = fs::read_to_string(&cache)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    let mut work = Work {
        known: &known,
        first,
        verified: vec![],
        hits: 0,
    };
    let mut retry = vec![];
    let mut folders: Vec<_> = ["dlssnr-amd", "FSR4Fast"]
        .iter()
        .map(|name| from.join(name))
        .filter(|dir| dir.is_dir())
        .collect();
    while let Some(folder) = folders.pop() {
        let name = relative(from, &folder);
        let target = bin.join(folder.strip_prefix(from).map_err(io::Error::other)?);
        fs::create_dir_all(&target)?;
        // Listing a folder also gives sizes and times on Windows, without a look at each file.
        let mut installed = HashMap::new();
        for entry in fs::read_dir(&target)? {
            let entry = entry?;
            let data = entry.metadata()?;
            if !data.is_dir() {
                installed.insert(entry.file_name().to_ascii_lowercase(), data);
            }
        }
        for entry in fs::read_dir(&folder)? {
            if stop() {
                return Err(Stop::Cancelled);
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
                continue;
            }
            let (source, file) = (entry.path(), entry.file_name());
            if kind.is_symlink() && source.is_dir() {
                continue;
            }
            let target = target.join(&file);
            let name = format!("{name}\\{}", file.to_string_lossy());
            let old = installed.get(&file.to_ascii_lowercase());
            match work.file(&name, &source, &target, old) {
                Ok(()) => {}
                Err(Stop::Cancelled) => return Err(Stop::Cancelled),
                // Also when `first` failed, which says so again when these are tried.
                Err(Stop::Failed(_)) => retry.push((source, target)),
            }
        }
    }
    if work.verified.len() != work.hits || known.len() != work.hits {
        // An install that may not be written to does without.
        let lines: String = work.verified.iter().map(|l| format!("{l}\r\n")).collect();
        let _ = files::write_whole(&cache, lines.as_bytes());
    }
    Ok(retry)
}
