//! `Export-LogFiles`: the zips a player gets on the desktop.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::bundle::{Bundle, Size, name_of};
use super::headline::Session;

/// The largest zip that a player is asked to attach somewhere.
pub const SHARE_LIMIT: u64 = 8 << 20;

/// What `Export-LogFiles` put on the desktop.
#[derive(Debug, PartialEq, Eq)]
pub struct Export {
    pub full: PathBuf,
    pub full_size: u64,
    /// The small one for sharing, when the full one is large.
    pub share: Option<(PathBuf, u64)>,
}

/// `Export-LogFiles`: the complete report, and a small one beside it when that is large. `None` without logs.
pub fn export(
    bundle: &Bundle,
    desktop: &Path,
    session: Option<&Session>,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Option<Export>> {
    export_above(SHARE_LIMIT, bundle, desktop, session, stopped)
}

pub fn export_above(
    limit: u64,
    bundle: &Bundle,
    desktop: &Path,
    session: Option<&Session>,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Option<Export>> {
    let Some(zip) = bundle.make(Size::Whole, session, stopped)? else {
        return Ok(None);
    };
    let full = desktop.join(name_of(&zip.0));
    move_out(&zip.0, &full)?;
    let full_size = fs::metadata(&full)?.len();
    let mut share = None;
    if full_size > limit {
        let name = name_of(&full).replacen("jaxe-logs-", "jaxe-share-", 1);
        // The full one is there already: trouble with the small one is only told.
        share = small(limit, bundle, &desktop.join(name), session, stopped).unwrap_or(None);
    }
    Ok(Some(Export {
        full,
        full_size,
        share,
    }))
}

fn small(
    limit: u64,
    bundle: &Bundle,
    to: &Path,
    session: Option<&Session>,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Option<(PathBuf, u64)>> {
    for characters in [1 << 20, 120_000] {
        let Some(zip) = bundle.make(Size::Share(characters), session, stopped)? else {
            break;
        };
        let size = fs::metadata(&zip.0)?.len();
        if size <= limit {
            move_out(&zip.0, to)?;
            return Ok(Some((to.to_owned(), size)));
        }
    }
    Ok(None)
}

/// Moves the finished zip, also to another drive. Nothing half written has its name there.
fn move_out(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let moved = fs::copy(from, &part).and_then(|_| fs::rename(&part, to));
    if moved.is_err() {
        let _ = fs::remove_file(&part);
    }
    moved
}
