//! Folders of the cache moved, copied and merged: `Merge-Tree`. Nothing here removes a file before another one with its
//! name is complete in the folder that stays, and the two folders are never the same one.

use std::fs::{self, File, FileTimes};
use std::io::{self, ErrorKind, Read, Write};
use std::panic::resume_unwind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::{self, ScopedJoinHandle};
use std::time::{Duration, Instant};

use same_file::Handle;

use crate::files;
use crate::text;
use crate::ui::{Done, Stop, Ui};

/// A copy that is not whole yet. Nothing else uses this name, so one that was left behind can go.
const PART: &str = ".jaxe-part";

/// The place a path leads to, through every link. The end of it may not be there yet.
pub(super) fn real(path: &Path) -> io::Result<PathBuf> {
    let full = std::path::absolute(path)?;
    for above in full.ancestors() {
        match fs::canonicalize(above) {
            Ok(real) => {
                let rest = full.strip_prefix(above).map_err(io::Error::other)?;
                return Ok(plain(real).join(rest).components().collect());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(full)
}

/// Windows answers with `\\?\C:\...`, which players do not know.
fn plain(path: PathBuf) -> PathBuf {
    let text = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
    match text.map(|path| (path, path.strip_prefix(r"UNC\"))) {
        Some((_, Some(share))) => PathBuf::from(format!(r"\\{share}")),
        Some((path, None)) => PathBuf::from(path),
        None => path,
    }
}

/// Whether `path` is `folder` or in it. The folders themselves are compared and not only their names, so another
/// spelling, a link, a mapped drive or a share of this PC does not hide it.
pub(super) fn is_inside(path: &Path, folder: &Path) -> io::Result<bool> {
    let (path, name) = (real(path)?, real(folder)?);
    let folder = match Handle::from_path(folder) {
        Ok(folder) => Some(folder),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let is_it = |above: &Path| {
        let same = |f: &Handle| Handle::from_path(above).is_ok_and(|above| above == *f);
        above == name || folder.as_ref().is_some_and(same)
    };
    Ok(path.ancestors().any(is_it))
}

/// Whether one of the two is the other or in it: then nothing can move from one to the other.
pub(super) fn overlap(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(is_inside(a, b)? || is_inside(b, a)?)
}

pub(super) fn is_same(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(is_inside(a, b)? && is_inside(b, a)?)
}

/// `GetPathRoot` of both, where their links lead.
pub(super) fn same_drive(a: &Path, b: &Path) -> io::Result<bool> {
    let root = |path: &Path| {
        io::Result::Ok(match real(path)?.components().next() {
            Some(Component::Prefix(prefix)) => Some(prefix.as_os_str().to_ascii_uppercase()),
            _ => None,
        })
    };
    Ok(root(a)? == root(b)?)
}

/// Renames a file or a folder, which fails to another drive.
pub(super) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if tests::is_other_drive(from) != tests::is_other_drive(to) {
        return Err(ErrorKind::CrossesDevices.into());
    }
    files::patiently(|| fs::rename(from, to))
}

/// `Merge-Tree` with `$move`: moves into `to` what it does not have, and removes `from`. What `to` has is in use and
/// stays. Every file is whole in one of the two at any moment, so this can end anywhere and go on later. `go_on` is
/// asked before each step.
pub(super) fn absorb(from: &Path, to: &Path, go_on: &dyn Fn() -> Done) -> Done {
    if fs::symlink_metadata(from).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Ok(());
    }
    // In one and the same folder every file would count as a duplicate.
    if overlap(from, to)? {
        return Err(text!("shaders.insideCache").into());
    }
    refuse_link(from)?;
    go_on()?;
    move_entry(from, &real(to)?, go_on)
}

/// A link leads somewhere else, maybe back into the other folder.
fn refuse_link(path: &Path) -> io::Result<()> {
    match files::is_link(path) {
        true => Err(ErrorKind::Unsupported.into()),
        false => Ok(()),
    }
}

fn move_folder(from: &Path, to: &Path, go_on: &dyn Fn() -> Done) -> Done {
    refuse_link(to)?;
    fs::create_dir_all(to)?;
    let mut failed = None;
    for entry in fs::read_dir(from)? {
        go_on()?;
        let entry = entry?;
        let target = to.join(entry.file_name());
        match move_entry(&entry.path(), &target, go_on) {
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            // One file that something else has open is no reason to leave the others.
            Err(stop) => failed = failed.or(Some(stop)),
            Ok(()) => {}
        }
    }
    go_on()?;
    match failed {
        Some(stop) => Err(stop),
        None => Ok(fs::remove_dir(from)?),
    }
}

fn move_entry(from: &Path, to: &Path, go_on: &dyn Fn() -> Done) -> Done {
    if from.to_string_lossy().ends_with(PART) {
        return Ok(fs::remove_file(from)?);
    }
    let there = fs::symlink_metadata(to).ok();
    // This fails to another drive, and for a folder with an open file in it: the others can still go one by one.
    if there.is_none() && rename(from, to).is_ok() {
        return Ok(());
    }
    refuse_link(from)?;
    if from.is_dir() {
        return move_folder(from, to, go_on);
    }
    match there {
        Some(there) if there.is_file() => {}
        Some(_) => return Err(io::Error::from(ErrorKind::AlreadyExists).into()),
        None => copy_file(from, to, true)?,
    }
    go_on()?;
    Ok(files::patiently(|| fs::remove_file(from))?)
}

/// `Merge-Tree` without `$move`, `robocopy /E /XO`: copies what is missing or newer.
pub(super) fn copy_newer(from: &Path, to: &Path, go_on: &dyn Fn() -> Done) -> Done {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        go_on()?;
        let entry = entry?;
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        let meta = entry.metadata()?;
        if meta.is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_newer(&path, &target, go_on)?;
        } else if is_wanted(&meta, &target)? {
            copy_file(&path, &target, false)?;
        }
    }
    Ok(())
}

fn is_wanted(meta: &fs::Metadata, target: &Path) -> io::Result<bool> {
    let there = match fs::metadata(target) {
        Ok(there) => there,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    let (new, old) = (meta.modified()?, there.modified()?);
    Ok(new > old || new == old && meta.len() != there.len())
}

/// Copies a file with its time. It gets its name when it is whole, so the engine never reads half of one. `flush`: it is
/// on the drive when this returns, for an original that goes then.
fn copy_file(from: &Path, to: &Path, flush: bool) -> io::Result<()> {
    let mut part = to.as_os_str().to_owned();
    part.push(PART);
    let part = PathBuf::from(part);
    let result = (|| {
        files::patiently(|| fs::copy(from, &part))?;
        let time = fs::metadata(from)?.modified()?;
        let file = File::options().write(true).open(&part)?;
        file.set_times(FileTimes::new().set_modified(time))?;
        if flush {
            file.sync_all()?;
        }
        drop(file);
        files::patiently(|| fs::rename(&part, to))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Copies a whole folder into a new one. When this returns, every file is complete and on the drive. Eight files at a
/// time, as `robocopy /MT:8`: waiting for the drive after each of 100,000 shaders takes long one by one.
pub(super) fn copy_all(from: &Path, to: &Path, ui: &dyn Ui) -> Done {
    let mut files = vec![];
    list(from, &mut files)?;
    fs::create_dir(to)?;
    let progress = Progress {
        ui,
        all: files.iter().map(|(_, size)| size).sum(),
        done: Mutex::new((0, Instant::now())),
    };
    let queue = Mutex::new(files.iter());
    let work = || {
        loop {
            let Some((path, size)) = lock(&queue).next() else {
                return Ok(());
            };
            let name = path.strip_prefix(from).map_err(io::Error::other)?;
            if let Err(stop) = copy_new(path, &to.join(name), *size, &progress) {
                // Nothing is left for the others to begin.
                *lock(&queue) = [].iter();
                return Err(stop);
            }
        }
    };
    thread::scope(|scope| {
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(work)).collect();
        let end =
            |thread: ScopedJoinHandle<Done>| thread.join().unwrap_or_else(|e| resume_unwind(e));
        threads.into_iter().try_for_each(end)
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The files of a folder with their sizes. Fails for a link, which the copy would not have.
fn list(folder: &Path, files: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            list(&entry.path(), files)?;
        } else if meta.is_file() {
            files.push((entry.path(), meta.len()));
        } else {
            return Err(ErrorKind::Unsupported.into());
        }
    }
    Ok(())
}

fn copy_new(from: &Path, to: &Path, size: u64, progress: &Progress) -> Done {
    fs::create_dir_all(to.parent().unwrap_or(to))?;
    let mut source = files::patiently(|| File::open(from))?;
    let mut target = File::create_new(to)?;
    let mut buffer = vec![0; size.clamp(1, 1 << 20) as usize];
    let mut done = 0;
    loop {
        progress.ui.check()?;
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        target.write_all(&buffer[..n])?;
        done += n as u64;
        progress.add(n as u64);
    }
    // Something writes to the original, so this may be half of it.
    if done != size {
        return Err(io::Error::from(ErrorKind::ResourceBusy).into());
    }
    target.set_times(FileTimes::new().set_modified(source.metadata()?.modified()?))?;
    Ok(target.sync_all()?)
}

struct Progress<'a> {
    ui: &'a dyn Ui,
    all: u64,
    /// The bytes that are done, and when the window was told last.
    done: Mutex<(u64, Instant)>,
}

impl Progress<'_> {
    fn add(&self, bytes: u64) {
        let mut done = lock(&self.done);
        done.0 += bytes;
        if done.1.elapsed() > Duration::from_millis(200) {
            done.1 = Instant::now();
            let part = done.0 as f64 / self.all.max(1) as f64;
            self.ui.step(text!("shaders.moving"), Some(part.min(1.0)));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        /// A folder that counts as another drive.
        pub static OTHER_DRIVE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    pub fn is_other_drive(path: &Path) -> bool {
        OTHER_DRIVE.with_borrow(|drive| {
            let is_on = |drive: &PathBuf| real(path).unwrap().starts_with(real(drive).unwrap());
            drive.as_ref().is_some_and(is_on)
        })
    }

    /// Every file below a folder with its content, by its path in it. A folder that is not there has none.
    pub fn all(folder: &Path) -> Vec<(String, String)> {
        let mut files = vec![];
        if folder.exists() {
            list(folder, &mut files).unwrap();
        }
        let name = |path: &Path| path.strip_prefix(folder).unwrap().display().to_string();
        let text = |path: &Path| fs::read_to_string(path).unwrap();
        let mut all: Vec<_> = files.iter().map(|(p, _)| (name(p), text(p))).collect();
        all.sort();
        all
    }

    #[test]
    fn a_full_path_is_written_as_players_know_it() {
        for (path, shown) in [
            (r"\\?\C:\Games\cache", r"C:\Games\cache"),
            (r"\\?\UNC\pc\games", r"\\pc\games"),
            ("/games/cache", "/games/cache"),
        ] {
            assert_eq!(plain(path.into()), PathBuf::from(shown));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_is_found_behind_links_and_before_it_is_made() {
        let t = crate::testing::ctx("merge-inside");
        t.file("cache/shaders/x", "");
        t.file("cache2/x", "");
        let (cache, alias) = (t.dir().join("cache"), t.dir().join("alias"));
        std::os::unix::fs::symlink(cache.join("shaders"), &alias).unwrap();
        let inside = |path: &Path, folder: &Path| is_inside(path, folder).unwrap();
        assert!(inside(&alias.join("new/jaxe-cache"), &cache));
        assert!(!inside(&cache, &alias) && overlap(&cache, &alias).unwrap());
        assert!(!overlap(&t.dir().join("cache2"), &cache).unwrap());
        let new = t.dir().join("new");
        assert!(is_same(&new, &new).unwrap() && inside(&new.join("x"), &new));
        assert!(!is_same(&new, &cache).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_never_goes_into_itself_or_through_a_link() {
        let t = crate::testing::ctx("merge-self");
        t.file("cache/shaders/x", "kept");
        t.file("other/shaders/y", "kept");
        let (cache, other) = (t.dir().join("cache"), t.dir().join("other"));
        let link = |to: &Path, name: &str| {
            let link = t.dir().join(name);
            std::os::unix::fs::symlink(to, &link).unwrap();
            link
        };
        let alias = link(&cache, "alias");
        let go = || Ok(());
        for (from, to) in [(&cache, &alias), (&alias, &cache), (&cache, &cache)] {
            assert!(absorb(from, to, &go).is_err());
        }
        // A link further down leads back.
        link(&cache.join("shaders"), "other/pipelines");
        t.file("cache/pipelines/z", "kept");
        fs::create_dir(t.dir().join("third")).unwrap();
        link(&cache.join("shaders"), "third/shaders");
        for from in [&other, &t.dir().join("third")] {
            assert!(absorb(from, &cache, &go).is_err());
        }
        assert!(absorb(&cache, &t.dir().join("third"), &go).is_err());
        for left in ["cache/shaders/x", "cache/shaders/y", "third/pipelines/z"] {
            assert_eq!(fs::read(t.dir().join(left)).unwrap(), b"kept", "{left}");
        }
    }
}
