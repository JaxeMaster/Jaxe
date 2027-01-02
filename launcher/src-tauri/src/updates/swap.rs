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

mod guard;

use crate::files::{self, patiently};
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
        let _parents = guard::parents(root, &path, false)?;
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

fn version_in(dir: &Path) -> io::Result<Option<String>> {
    match patiently(|| fs::read(dir.join(VERSION))) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Copies a file with its age. The copy is whole and on the drive before it has its name.
fn copy(root: &Path, from: &Path, to: &Path) -> io::Result<()> {
    let _source = guard::parents(root, from, false)?;
    let _destination = guard::parents(root, to, true)?;
    files::write_then(to, &patiently(|| fs::read(from))?, |temp| {
        #[cfg(windows)]
        files::DownloadMarker::read(from)?.apply(temp)?;
        patiently(|| guard::rename(root, temp, to))
    })?;
    guard::check(root, from)?;
    guard::check(root, to)?;
    let age = fs::metadata(from)?.modified()?;
    patiently(|| File::options().write(true).open(to))?.set_modified(age)
}

/// Retain the checked directories through the temporary file and every retry.
fn write_checked(root: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let _parents = guard::parents(root, path, true)?;
    files::write_then(path, data, |temp| {
        patiently(|| guard::rename(root, temp, path))
    })
}

fn shown(path: &str) -> String {
    path.replace('/', "\\")
}

/// Every file below `dir`, with `/` between the names.
fn files_in(dir: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, before: &str, found: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            guard::check(dir, &entry.path())?;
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

    /// New files, backups and live files can each have different parents.
    /// Check all three before committing the journal or replaying it.
    fn destinations(&self, path: &str) -> io::Result<()> {
        for dir in [self.root.to_owned(), self.new_files(), self.old_files()] {
            let item = dir.join(path);
            guard::check(self.root, &item)?;
            if path == PACK && item.is_dir() {
                guard::tree(self.root, &item)?;
            }
        }
        guard::check(self.root, &self.dir.join("bad"))?;
        Ok(())
    }

    /// The files that the release brings, checked before anything changes. Its shaders are one of them.
    fn plan(&self, build: &str) -> Done<Vec<String>> {
        static BUILD: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+){1,3}$").expect("valid"));
        if !BUILD.is_match(build) {
            return Err(text!("updates.badVersion").into());
        }
        let new = self.new_files();
        self.destinations(PACK)?;
        self.destinations(BINDINGS)?;
        self.destinations(VERSION)?;
        for required in ["jaxe.ps1", "bin/jaxe.exe", "jaxe Launcher.cmd"] {
            guard::check(self.root, &new.join(required))?;
            if !new.join(required).is_file() {
                return Err(text!("updates.packageLacks", &shown(required)).into());
            }
        }
        // Some older archives have the version.txt of the build before.
        write_checked(self.root, &new.join(VERSION), build.as_bytes())?;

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
            self.destinations(path)?;
            if path != PACK && self.root.join(path).is_dir() {
                return Err(text!("updates.folderInWay", &shown(path)).into());
            }
        }
        Ok(paths)
    }

    fn write(&self, journal: &Journal) -> io::Result<()> {
        guard::check(self.root, &self.journal())?;
        write_checked(self.root, &self.journal(), &serde_json::to_vec(journal)?)
    }

    /// `None` when nothing was changed yet.
    fn read(&self) -> io::Result<Option<Journal>> {
        guard::check(self.root, &self.journal())?;
        let bytes = match patiently(|| fs::read(self.journal())) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
            Ok(bytes) => bytes,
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
        self.write(&journal)?;
        Ok(Some(journal))
    }

    /// Whether taking an update back may touch this: not the player's, not outside the install, and not
    /// half a copy. The journal is only a file, and could say anything, also a short name like `PROFIL~1.JSO`.
    fn may_change(path: &str) -> bool {
        let is_plain =
            !path.contains(['\\', '~']) && !path.ends_with('/') && !path.ends_with(".tmp");
        is_plain && !is_kept(path) && files::entry_path(path).is_some()
    }

    /// Puts `from` in the place of `to` in one step. Only what cannot be replaced, a folder or on Windows a program that
    /// runs, such as this launcher, is moved away first, and comes back when `from` does not take its place.
    fn exchange(&self, from: &Path, to: &Path) -> io::Result<()> {
        let result = patiently(|| guard::rename(self.root, from, to));
        if result.is_ok() || !guard::check(self.root, to)? {
            return result;
        }
        // Fails while another program has `from`, before anything is moved.
        guard::rename(self.root, from, from)?;
        let aside = self.away(to)?;
        guard::rename(self.root, from, to).inspect_err(|_| {
            let _ = patiently(|| guard::rename(self.root, &aside, to));
        })
    }

    /// Moves something out of the way, and says where to.
    fn away(&self, path: &Path) -> io::Result<PathBuf> {
        let bad = self.dir.join("bad");
        guard::check(self.root, &bad)?;
        guard::create_dir(self.root, &bad, false)?;
        let mut free = None;
        for n in 0..=u32::MAX {
            let item = bad.join(n.to_string());
            if !guard::check(self.root, &item)? {
                free = Some(item);
                break;
            }
        }
        let free = free.ok_or(io::ErrorKind::AlreadyExists)?;
        patiently(|| guard::rename(self.root, path, &free))?;
        Ok(free)
    }

    /// `before` runs ahead of each change.
    fn put(&self, path: &str, before: &dyn Fn() -> Done) -> Done {
        self.destinations(path)?;
        let to = self.root.join(path);
        let old = self.old_files().join(path);
        if let Some(folder) = to.parent()
            && folder != self.root
        {
            guard::create_dir(self.root, folder, false)?;
        }
        if guard::check(self.root, &to)? {
            before()?;
            self.destinations(path)?;
            if path == PACK {
                guard::create_dir(self.root, &self.old_files().join("bin"), false)?;
                patiently(|| guard::rename(self.root, &to, &old))?;
            } else {
                copy(self.root, &to, &old)?;
            }
        }
        before()?;
        self.destinations(path)?;
        Ok(self.exchange(&self.new_files().join(path), &to)?)
    }

    /// Takes back what was done, however far it came. Can be interrupted and done again.
    fn undo(&self, journal: &Journal, before: &dyn Fn()) -> io::Result<()> {
        guard::tree(self.root, &self.dir)?;
        let old = self.old_files();
        let mut paths = vec![VERSION.to_owned(), PACK.to_owned()];
        if old.is_dir() {
            paths.extend(files_in(&old)?);
        }
        paths.extend_from_slice(&journal.added);
        paths.retain(|path| Self::may_change(path));
        for path in &paths {
            self.destinations(path)?;
        }
        for path in &paths {
            if path != PACK && self.root.join(path).is_dir() {
                continue;
            }
            let (to, old) = (self.root.join(path), old.join(path));
            // What is still among the new files was not put in place: the file there is the old one, or somebody else's.
            let installed = guard::check(self.root, &to)?;
            if guard::check(self.root, &self.new_files().join(path))? && installed {
                continue;
            }
            if guard::check(self.root, &old)? {
                before();
                self.destinations(path)?;
                self.exchange(&old, &to)?;
            } else if journal.added.contains(path) && installed {
                before();
                self.destinations(path)?;
                self.away(&to)?;
            }
        }
        Ok(())
    }

    /// Removes the work folder.
    fn clear(&self, before: &dyn Fn()) -> io::Result<()> {
        // First: without the other files it would mean something else.
        before();
        guard::tree(self.root, &self.dir)?;
        match patiently(|| {
            let _parents = guard::parents(self.root, &self.journal(), false)?;
            fs::remove_file(self.journal())
        }) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => before(),
        }
        // A program that still runs from here stays until the next start.
        guard::tree(self.root, &self.dir)?;
        let _ = guard::remove_tree(self.root, &self.dir);
        Ok(())
    }

    /// Extra shaders can be the player's own. When the release does not have every file of the old pack, a copy of it
    /// stays outside the engine's search path. Returns its folder.
    fn keep_extra_shaders(&self) -> io::Result<Option<PathBuf>> {
        self.destinations(PACK)?;
        let (old, new) = (self.old_files().join(PACK), self.root.join(PACK));
        if !old.is_dir() {
            return Ok(None);
        }
        let shaders = files_in(&old)?;
        if shaders.iter().all(|path| new.join(path).is_file()) {
            return Ok(None);
        }
        let backups = self.root.join("backups");
        guard::check(self.root, &backups)?;
        guard::create_dir(self.root, &backups, false)?;
        let stamp = chrono::Local::now().format("shaders-%Y%m%d-%H%M%S-%3f");
        let to = backups.join(stamp.to_string());
        guard::check(self.root, &to)?;
        guard::create_dir(self.root, &to, true)?;
        let copied = shaders
            .iter()
            .try_for_each(|path| copy(self.root, &old.join(path), &to.join(path)));
        if let Err(error) = copied {
            if guard::tree(self.root, &to).is_ok() {
                let _ = guard::remove_tree(self.root, &to);
            }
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
    if !guard::check(root, &work.dir)? {
        return Ok(false);
    }
    guard::tree(root, &work.dir)?;
    guard::check(root, &root.join(VERSION))?;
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
    guard::check(root, &root.join(WORK)).unwrap_or(true)
}

/// Only entries inside the prepared zip tree can be created or timestamped.
pub(super) struct StageEntry {
    _parents: guard::Parents,
}

pub(super) fn hold_entry(root: &Path, file: &Path, create: bool) -> io::Result<StageEntry> {
    let stage = Work::at(root).dir.join("zip");
    Ok(StageEntry {
        _parents: guard::stage(root, &stage, file, create)?,
    })
}

/// Inspect the extracted tree before looking for the launcher recursively.
pub(super) fn check_staging(root: &Path) -> io::Result<()> {
    guard::tree(root, &Work::at(root).dir.join("zip"))
}

/// The folder in the install to unpack a release into. It is not there yet.
pub fn prepare(root: &Path) -> Done<PathBuf> {
    settle(root)?;
    let dir = root.join(WORK);
    // `bad` can still have a launcher that runs.
    for name in ["zip", "new", "old"] {
        let left = dir.join(name);
        if guard::check(root, &left)? {
            guard::tree(root, &left)?;
            guard::remove_tree(root, &left)?;
        }
    }
    guard::check(root, &dir)?;
    guard::create_dir(root, &dir, false)?;
    Ok(dir.join("zip"))
}

/// Removes what was unpacked and not used. The old files of an update that could not be taken back stay.
pub fn discard(root: &Path) {
    let work = Work::at(root);
    if matches!(guard::check(root, &work.journal()), Ok(false))
        && guard::tree(root, &work.dir).is_ok()
    {
        let _ = guard::remove_tree(root, &work.dir);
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
    if !source.starts_with(work.dir.join("zip")) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    guard::tree(root, &work.dir)?;
    patiently(|| guard::rename(root, source, &work.new_files()))?;
    let paths = work.plan(build)?;
    let mut added = Vec::new();
    for path in &paths {
        if !guard::check(root, &root.join(path))? {
            added.push(path.clone());
        }
    }
    let journal = Journal {
        was: version_in(root)?,
        added,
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
    if let Some(copy) = shaders
        && guard::tree(root, &copy).is_ok()
    {
        let _ = guard::remove_tree(root, &copy);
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
