//! Path checks for an update under the install lock. Inspect components in
//! order, including the final name. Missing children can be created later.
//! Recheck at each mutation, including retries and recovery after a restart.

use std::fs;
use std::io;
use std::path::{Component, Path};

fn inspect(path: &Path) -> io::Result<Option<fs::Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    let redirected = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let redirected = meta.file_type().is_symlink();
    if redirected || !(meta.is_dir() || meta.is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            path.display().to_string(),
        ));
    }
    Ok(Some(meta))
}

/// Whether a safe path already exists. Never treat a failed inspection as absence.
pub(super) fn check(root: &Path, path: &Path) -> io::Result<bool> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if root.as_os_str().is_empty() || !inspect(root)?.is_some_and(|m| m.is_dir()) {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    let mut at = root.to_path_buf();
    let mut components = relative.components().peekable();
    let mut present = true;
    while let Some(part) = components.next() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let text = name.to_str().ok_or(io::ErrorKind::InvalidFilename)?;
        if text.contains([':', '\\']) || text.ends_with(['.', ' ']) {
            return Err(io::ErrorKind::InvalidFilename.into());
        }
        at.push(name);
        if present {
            let meta = inspect(&at)?;
            if components.peek().is_some() && meta.as_ref().is_some_and(|m| !m.is_dir()) {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            present = meta.is_some();
        }
    }
    Ok(present)
}

/// Inspect directories before a recursive walk, a whole-directory move or cleanup.
pub(super) fn tree(root: &Path, dir: &Path) -> io::Result<()> {
    if !check(root, dir)? {
        return Ok(());
    }
    let mut pending = vec![dir.to_owned()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let meta = inspect(&path)?.ok_or(io::ErrorKind::NotFound)?;
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(())
}

pub(super) fn rename(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let _source = parents(root, from, false)?;
    let _target = parents(root, to, false)?;
    if !check(root, from)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    check(root, to)?;
    fs::rename(from, to)
}

/// A Windows update must keep directory names stable for the entire mutation.
/// Directory handles share reads and writes, but not deletion or renaming.
#[must_use]
pub(super) struct Parents {
    #[cfg(windows)]
    _held: Vec<fs::File>,
}

#[cfg(windows)]
fn hold(dir: &Path) -> io::Result<fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const LIST_DIRECTORY_AND_READ_ATTRIBUTES: u32 = 0x81;
    const OPEN_REPARSE_POINT: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    const SHARE_READ_WRITE: u32 = 3;
    let file = fs::File::options()
        .access_mode(LIST_DIRECTORY_AND_READ_ATTRIBUTES)
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
        .open(dir)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

/// Pin the install and each directory through the immediate parent of the
/// final component. Never create a directory that has not been validated.
pub(super) fn parents(root: &Path, path: &Path, create: bool) -> io::Result<Parents> {
    check(root, path)?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let relative = parent
        .strip_prefix(root)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut at = root.to_owned();
    #[cfg(windows)]
    let mut held = vec![hold(root)?];
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        at.push(name);
        if create && inspect(&at)?.is_none() {
            match fs::create_dir(&at) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        #[cfg(windows)]
        held.push(hold(&at)?);
        #[cfg(not(windows))]
        if !inspect(&at)?.is_some_and(|m| m.is_dir()) {
            return Err(io::ErrorKind::NotADirectory.into());
        }
    }
    check(root, path)?;
    Ok(Parents {
        #[cfg(windows)]
        _held: held,
    })
}

pub(super) fn create_dir(root: &Path, path: &Path, unique: bool) -> io::Result<()> {
    let _chain = parents(root, path, true)?;
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e)
            if !unique
                && e.kind() == io::ErrorKind::AlreadyExists
                && inspect(path)?.is_some_and(|m| m.is_dir()) =>
        {
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub(super) fn remove_tree(root: &Path, path: &Path) -> io::Result<()> {
    if !check(root, path)? {
        return Ok(());
    }
    let _chain = parents(root, path, false)?;
    tree(root, path)?;
    fs::remove_dir_all(path)
}

/// A release may only touch entries strictly below its own staging directory.
pub(super) fn stage(root: &Path, folder: &Path, file: &Path, create: bool) -> io::Result<Parents> {
    if file == folder || !file.starts_with(folder) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    parents(root, file, create)
}
