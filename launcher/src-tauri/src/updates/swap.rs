//! Puts the files of a release in the place of the install's: `Install-LauncherFiles`. The old files stay on the same
//! drive until the last new one is in place, and whatever ends the work half way, the install is put back.
//!
//! The PowerShell launcher copies from the temporary folder and can only put things back itself. Here the release is
//! unpacked inside the install first, in `.jaxe-update`, with these names:
//!
//! - `new` the release
//! - `old` a copy of each file that was replaced
//! - `bad` what was taken away again
//! - `journal.json` written before the first change. While it is there, an update goes on or was interrupted
//!
//! `version.txt` is put in place last and taken back first. So an install with the journal and still, or again, the old
//! `version.txt` is half of an update, and `settle` takes that back at the next start.
//!
//! Each new file goes over the old one in one step, so none is ever missing: something must be left to start and put
//! things right.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::files::{self, is_link, patiently};
use crate::text;
use crate::text::{Arg, Text};
use crate::ui::{Done, Stop};

const WORK: &str = ".jaxe-update";
/// Shared with the PowerShell launcher, which also takes it for its neural packages.
const LOCK: &str = ".jaxe-update.lock";
/// The shaders of the engine. They change as one: it would also load a newer one that was left.
const PACK: &str = "bin/shader-replace";
const VERSION: &str = "version.txt";
const BINDINGS: &str = "bin/bindings.ini";
/// What is the player's, also when a release brings its own.
const KEPT: [&str; 11] = [
    "jaxe.ini",
    "profiles.json",
    "winpos.json",
    "data",
    "backups",
    "cache",
    "logs",
    "ultrawide",
    "mods",
    WORK,
    LOCK,
];

/// Held while the files of the install change. Another launcher that wants to waits for its turn.
pub struct Lock {
    _file: File,
    #[cfg(not(windows))]
    path: PathBuf,
}

impl Lock {
    pub fn take(root: &Path) -> io::Result<Self> {
        let path = root.join(LOCK);
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
            options.share_mode(0);
            options.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
            Ok(Self {
                _file: options.open(path)?,
            })
        }
        #[cfg(not(windows))]
        {
            let file = options.open(&path)?;
            file.try_lock()?;
            Ok(Self { _file: file, path })
        }
    }
}

#[cfg(not(windows))]
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Serialize, Deserialize)]
struct Journal {
    /// The `version.txt` before.
    was: Option<String>,
    /// What the install did not have.
    added: Vec<String>,
}

struct Work<'a> {
    root: &'a Path,
    dir: PathBuf,
}

/// Whether a file is the player's. A release brings `bindings.ini` only to an install without one.
fn is_kept(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    KEPT.contains(&path.split('/').next().unwrap_or_default()) || path == BINDINGS
}

/// Older releases may contain files no longer allowed in a Windows package.
/// Match the radio filenames from the release checker, leaving other ViceHook installations alone.
fn retired(path: &str) -> bool {
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches([' ', '.']);
    path.starts_with("addons/addspotify/")
        || matches!(
            name,
            "jaxe launcher.exe"
                | "addspotify.zip"
                | "zspotifyradiotrial.dll"
                | "spotifyspatialaudio.exe"
                | "spotifyradiometadata.exe"
                | "radiocontrolpanel.exe"
        )
        || (name.starts_with("spotifyradiobridgecli-") && name.ends_with(".zip"))
}

/// Why an update that was interrupted cannot be taken back now, and what to do.
fn stuck(error: io::Error) -> Stop {
    Stop::Failed(vec![
        text!("updates.stuck", &error),
        text!("updates.stuckHint"),
    ])
}

/// What went wrong, without the words around it.
pub fn reason(line: Text) -> Arg {
    match line.args.first() {
        Some(arg) if line.key == "app.fileError" => arg.clone(),
        _ => line.into(),
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn version_in(dir: &Path) -> io::Result<Option<String>> {
    match patiently(|| fs::read(dir.join(VERSION))) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Copies a file with its age. The copy is whole and on the drive before it has its name.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    files::write_then(to, &patiently(|| fs::read(from))?, |temp| {
        #[cfg(windows)]
        files::DownloadMarker::read(from)?.apply(temp)?;
        patiently(|| fs::rename(temp, to))
    })?;
    let age = fs::metadata(from)?.modified()?;
    patiently(|| File::options().write(true).open(to))?.set_modified(age)
}

fn shown(path: &str) -> String {
    path.replace('/', "\\")
}

/// Every file below `dir`, with `/` between the names.
fn files_in(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, before: &str, found: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string();
            let name = name.map_err(|_| io::Error::from(io::ErrorKind::InvalidFilename))?;
            let path = format!("{before}{name}");
            match entry.file_type()?.is_dir() {
                true => walk(&entry.path(), &format!("{path}/"), found)?,
                false => found.push(path),
            }
        }
        Ok(())
    }
    let mut found = vec![];
    walk(dir, "", &mut found)?;
    found.sort();
    Ok(found)
}

impl<'a> Work<'a> {
    fn at(root: &'a Path) -> Self {
        let dir = root.join(WORK);
        Self { root, dir }
    }

    fn new_files(&self) -> PathBuf {
        self.dir.join("new")
    }

    fn old_files(&self) -> PathBuf {
        self.dir.join("old")
    }

    fn journal(&self) -> PathBuf {
        self.dir.join("journal.json")
    }

    /// The files that the release brings, checked before anything changes. Its shaders are one of them.
    fn plan(&self, build: &str) -> Done<Vec<String>> {
        static BUILD: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+){1,3}$").expect("valid"));
        if !BUILD.is_match(build) {
            return Err(text!("updates.badVersion").into());
        }
        let new = self.new_files();
        for required in ["jaxe.ps1", "bin/jaxe.exe", "jaxe Launcher.cmd"] {
            if !new.join(required).is_file() {
                return Err(text!("updates.packageLacks", &shown(required)).into());
            }
        }
        // Some older archives have the version.txt of the build before.
        files::write_whole(&new.join(VERSION), build.as_bytes())?;

        let as_one = new.join(PACK).is_dir() && self.root.join(PACK).is_dir();
        let own_bindings = self.root.join(BINDINGS).is_file();
        let mut paths = files_in(&new)?;
        paths.retain(|path| {
            let own = path.to_ascii_lowercase();
            let ours = !is_kept(path) || own == BINDINGS && !own_bindings;
            ours && own != VERSION
                && !retired(&own)
                && !(as_one && own.starts_with("bin/shader-replace/"))
        });
        if as_one {
            paths.insert(0, PACK.to_owned());
        }
        // Last, so that an install says it is the new version only when it is.
        paths.push(VERSION.to_owned());
        for path in &paths {
            if path != PACK && self.root.join(path).is_dir() {
                return Err(text!("updates.folderInWay", &shown(path)).into());
            }
        }
        Ok(paths)
    }

    fn write(&self, journal: &Journal) -> io::Result<()> {
        files::write_whole(&self.journal(), &serde_json::to_vec(journal)?)
    }

    /// `None` when nothing was changed yet.
    fn read(&self) -> io::Result<Option<Journal>> {
        let bytes = match patiently(|| fs::read(self.journal())) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) if files::is_busy(&error) => return Err(error),
            bytes => bytes.unwrap_or_default(),
        };
        if let Ok(journal) = serde_json::from_slice(&bytes) {
            return Ok(Some(journal));
        }
        // Damaged. What was replaced is in `old` all the same. What was added stays, as after a switch to an older
        // release.
        let journal = Journal {
            was: match version_in(&self.old_files())? {
                None => version_in(self.root)?,
                was => was,
            },
            added: vec![],
        };
        // For the next time, when this one does not get to the end.
        let _ = self.write(&journal);
        Ok(Some(journal))
    }

    /// Whether taking an update back may touch this: not the player's, not outside the install, not a folder, and not
    /// half a copy. The journal is only a file, and could say anything, also a short name like `PROFIL~1.JSO`.
    fn may_change(&self, path: &str) -> bool {
        let is_plain =
            !path.contains(['\\', '~']) && !path.ends_with('/') && !path.ends_with(".tmp");
        let clean = files::entry_path(path).filter(|_| is_plain && !is_kept(path));
        clean.is_some_and(|clean| path == PACK || !self.root.join(clean).is_dir())
    }

    /// Puts `from` in the place of `to` in one step. Only what cannot be replaced, a folder or on Windows a program that
    /// runs, such as this launcher, is moved away first, and comes back when `from` does not take its place.
    fn exchange(&self, from: &Path, to: &Path) -> io::Result<()> {
        let result = patiently(|| fs::rename(from, to));
        if result.is_ok() || !exists(to) {
            return result;
        }
        // Fails while another program has `from`, before anything is moved.
        fs::rename(from, from)?;
        let aside = self.away(to)?;
        fs::rename(from, to).inspect_err(|_| {
            let _ = patiently(|| fs::rename(&aside, to));
        })
    }

    /// Moves something out of the way, and says where to.
    fn away(&self, path: &Path) -> io::Result<PathBuf> {
        let bad = self.dir.join("bad");
        fs::create_dir_all(&bad)?;
        let free = (0u32..).map(|n| bad.join(n.to_string()));
        let free = free.into_iter().find(|p| !exists(p)).unwrap_or(bad);
        patiently(|| fs::rename(path, &free))?;
        Ok(free)
    }

    /// `before` runs ahead of each change.
    fn put(&self, path: &str, before: &dyn Fn() -> Done) -> Done {
        let to = self.root.join(path);
        let old = self.old_files().join(path);
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        if exists(&to) {
            before()?;
            if path == PACK {
                fs::create_dir_all(self.old_files().join("bin"))?;
                patiently(|| fs::rename(&to, &old))?;
            } else {
                copy(&to, &old)?;
            }
        }
        before()?;
        Ok(self.exchange(&self.new_files().join(path), &to)?)
    }

    /// Takes back what was done, however far it came. Can be interrupted and done again.
    fn undo(&self, journal: &Journal, before: &dyn Fn()) -> io::Result<()> {
        let old = self.old_files();
        let mut paths = vec![VERSION.to_owned(), PACK.to_owned()];
        if old.is_dir() {
            paths.extend(files_in(&old)?);
        }
        paths.extend_from_slice(&journal.added);
        for path in paths.iter().filter(|path| self.may_change(path)) {
            let (to, old) = (self.root.join(path), old.join(path));
            // What is still among the new files was not put in place: the file there is the old one, or somebody else's.
            if exists(&self.new_files().join(path)) && exists(&to) {
                continue;
            }
            if exists(&old) {
                before();
                self.exchange(&old, &to)?;
            } else if journal.added.contains(path) && exists(&to) {
                before();
                self.away(&to)?;
            }
        }
        Ok(())
    }

    /// Removes the work folder.
    fn clear(&self, before: &dyn Fn()) -> io::Result<()> {
        // First: without the other files it would mean something else.
        before();
        match patiently(|| fs::remove_file(self.journal())) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => before(),
        }
        // A program that still runs from here stays until the next start.
        let _ = fs::remove_dir_all(&self.dir);
        Ok(())
    }

    /// Extra shaders can be the player's own. When the release does not have every file of the old pack, a copy of it
    /// stays outside the engine's search path. Returns its folder.
    fn keep_extra_shaders(&self) -> io::Result<Option<PathBuf>> {
        let (old, new) = (self.old_files().join(PACK), self.root.join(PACK));
        if !old.is_dir() {
            return Ok(None);
        }
        let shaders = files_in(&old)?;
        if shaders.iter().all(|path| new.join(path).is_file()) {
            return Ok(None);
        }
        let backups = self.root.join("backups");
        fs::create_dir_all(&backups)?;
        let stamp = chrono::Local::now().format("shaders-%Y%m%d-%H%M%S-%3f");
        let to = backups.join(stamp.to_string());
        fs::create_dir(&to)?;
        let copied = shaders
            .iter()
            .try_for_each(|path| copy(&old.join(path), &to.join(path)));
        if let Err(error) = copied {
            let _ = fs::remove_dir_all(&to);
            return Err(error);
        }
        Ok(Some(to))
    }
}

/// Brings the install to rest, with the lock held: takes back an update that was interrupted, or clears up after one
/// that is complete. Whether something was taken back.
pub fn settle(root: &Path) -> Done<bool> {
    settle_with(root, &|| {}).map_err(stuck)
}

/// `before` runs ahead of each step.
fn settle_with(root: &Path, before: &dyn Fn()) -> io::Result<bool> {
    let work = Work::at(root);
    if !exists(&work.dir) {
        return Ok(false);
    }
    if is_link(&work.dir) {
        return Err(io::Error::other(format!("{WORK} is a link")));
    }
    // With another version than before, every new file is in place. Or the player or the PowerShell launcher has
    // installed one since, over whatever this update left, and taking files back would mix the two.
    let now = version_in(root)?;
    let half = work.read()?.filter(|journal| journal.was == now);
    if let Some(journal) = &half {
        work.undo(journal, before)?;
    }
    work.clear(before)?;
    Ok(half.is_some())
}

/// Whether there is something to settle.
pub fn is_unsettled(root: &Path) -> bool {
    exists(&root.join(WORK))
}

/// The folder in the install to unpack a release into. It is not there yet.
pub fn prepare(root: &Path) -> Done<PathBuf> {
    settle(root)?;
    let dir = root.join(WORK);
    // `bad` can still have a launcher that runs.
    for name in ["zip", "new", "old"] {
        let left = dir.join(name);
        if exists(&left) {
            fs::remove_dir_all(left)?;
        }
    }
    fs::create_dir_all(&dir)?;
    Ok(dir.join("zip"))
}

/// Removes what was unpacked and not used. The old files of an update that could not be taken back stay.
pub fn discard(root: &Path) {
    let work = Work::at(root);
    if !exists(&work.journal()) {
        let _ = fs::remove_dir_all(&work.dir);
    }
}

/// Puts the release in `source`, a folder below the one of `prepare`, in place and calls `restart`. When either fails,
/// everything is as before.
pub fn replace(
    root: &Path,
    source: &Path,
    build: &str,
    before: &dyn Fn() -> Done,
    restart: &dyn Fn() -> Done,
) -> Done {
    let work = Work::at(root);
    patiently(|| fs::rename(source, work.new_files()))?;
    let paths = work.plan(build)?;
    let added = paths.iter().filter(|path| !exists(&root.join(path)));
    let journal = Journal {
        was: version_in(root)?,
        added: added.cloned().collect(),
    };
    work.write(&journal)?;
    let doing = RefCell::new("");
    let mut shaders = None;
    let result = (|| {
        for path in &paths {
            if path == VERSION {
                doing.replace(PACK);
                shaders = work.keep_extra_shaders()?;
            }
            doing.replace(path);
            work.put(path, before)?;
        }
        doing.replace("launcher restart");
        restart()
    })();
    let Err(stop) = result else {
        // What cannot be cleared up now is at the next start.
        let _ = work.clear(&|| {});
        return Ok(());
    };
    if let Some(copy) = shaders {
        let _ = fs::remove_dir_all(copy);
    }
    let restored = work.undo(&journal, &|| {});
    let restored = restored.and_then(|()| work.clear(&|| {}));
    let lines = match stop {
        Stop::Cancelled if restored.is_ok() => return Err(Stop::Cancelled),
        Stop::Cancelled => vec![],
        Stop::Failed(lines) => lines,
    };
    let what = format!("[{}]", shown(&doing.borrow()));
    let mut lines = lines.into_iter();
    let why = lines.next().map_or(Arg::Plain(String::new()), reason);
    let first = match restored {
        Ok(()) => text!("updates.restored", &what, why),
        Err(_) => {
            text!(
                "updates.restoreIncomplete",
                &work.old_files().display(),
                &what,
                why
            )
        }
    };
    Err(Stop::Failed([first].into_iter().chain(lines).collect()))
}

#[cfg(test)]
pub mod tests;
