//! Copies, moves and removals of save folders. All changes to saves go through here: a copy is proven before anything
//! relies on it, a move never lands on something that is there, and only what this program made is removed.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::files::{self, patiently};
use crate::text;
use crate::ui::{Done, Stop, Ui};

/// Limits for a tree that turns in circles or was made to cause harm. The real ones are a few levels and files.
const DEEPEST: usize = 64;
const MOST: usize = 200_000;

/// What to do with links and junctions inside a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Links {
    /// For saves from elsewhere.
    Refuse,
    /// For the player's own: the engine reads versions that are junctions, and a backup has to hold what they show.
    Follow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Below the folder that was listed.
    pub path: PathBuf,
    /// `None` for a folder.
    pub size: Option<u64>,
    pub changed: Option<SystemTime>,
}

/// A link to what is not there or cannot be looked at now, as a junction to a drive that is not connected.
pub fn is_dead(path: &Path) -> bool {
    files::is_link(path) && fs::metadata(path).is_err()
}

pub fn unreachable(link: &Path) -> Stop {
    text!("saves.unreachable", &link.display()).into()
}

/// Everything in a folder, each folder before what is in it. A dead link is an error: what it shows would be missing
/// without a word.
pub fn list(root: &Path, links: Links) -> Done<Vec<Entry>> {
    if is_dead(root) {
        return Err(unreachable(root));
    }
    let mut found: Vec<Entry> = vec![];
    let mut folders = vec![(PathBuf::new(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let mut entries = fs::read_dir(root.join(&folder))?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let link = entry.file_type()?.is_symlink();
            if link && links == Links::Refuse {
                return Err(text!("saves.linked").into());
            }
            // Not the entry's own: Windows keeps the size of a file with several names there only for one of them.
            let about = match fs::metadata(entry.path()) {
                Err(_) if link => return Err(unreachable(&entry.path())),
                about => about?,
            };
            if link && about.is_dir() && circular(&entry.path())? {
                return Err(text!("saves.linked").into());
            }
            let path = folder.join(entry.file_name());
            if about.is_dir() {
                folders.push((path.clone(), depth + 1));
            } else if !about.is_file() {
                return Err(text!("saves.linked").into());
            }
            found.push(Entry {
                path,
                size: about.is_file().then_some(about.len()),
                // A folder's own time also changes when something only looks at it, on some drives.
                changed: about.modified().ok().filter(|_| about.is_file()),
            });
            if found.len() > MOST || depth > DEEPEST {
                return Err(text!("saves.tooMany").into());
            }
        }
    }
    Ok(found)
}

/// Whether a link shows a folder it is in itself.
fn circular(link: &Path) -> io::Result<bool> {
    let around = link.parent().unwrap_or(link).canonicalize()?;
    Ok(around.starts_with(link.canonicalize()?))
}

/// Copies a folder to a place where nothing is yet, reads every file of the copy again, and makes sure that the
/// original stayed the same meanwhile.
pub fn copy(from: &Path, to: &Path, links: Links, ui: &dyn Ui) -> Done {
    let before = list(from, links)?;
    let total: u64 = before.iter().filter_map(|e| e.size).sum();
    make_all(to.parent().unwrap_or(to))?;
    make(to)?;
    let mut done = 0;
    for entry in &before {
        ui.check()?;
        let target = to.join(&entry.path);
        match entry.size {
            None => make(&target)?,
            Some(size) => {
                copy_file(&from.join(&entry.path), &target)?;
                done += size;
                ui.step(
                    text!("saves.copying"),
                    Some(done as f64 / total.max(1) as f64),
                );
            }
        }
    }
    if list(from, links)? != before {
        return Err(text!("saves.changed").into());
    }
    let plain = |list: Vec<Entry>| {
        let mut list: Vec<_> = list.into_iter().map(|e| (e.path, e.size)).collect();
        list.sort();
        list
    };
    if plain(list(to, Links::Refuse)?) != plain(before) {
        return Err(text!("saves.copyDiffers").into());
    }
    Ok(())
}

/// Copies a file with its time, which the game shows as the time of the save, and reads the copy again. Fails when
/// there is a file already.
pub fn copy_file(from: &Path, to: &Path) -> Done {
    let harm = harm::file()?;
    let mut source = patiently(|| File::open(from))?;
    let time = source.metadata()?.modified()?;
    let mut target = File::create_new(to)?;
    let read = hash(&mut source, |data| harm.write(&mut target, data))?;
    target.set_modified(time)?;
    // Tests copy thousands of files, and turn no computer off.
    if !cfg!(test) {
        target.sync_all()?;
    }
    drop(target);
    if hash(&mut File::open(to)?, |_| Ok(()))? != read {
        return Err(text!("saves.copyDiffers").into());
    }
    Ok(())
}

/// Reads to the end, gives every piece to `each`, and returns the SHA-256.
pub fn hash(
    from: &mut dyn Read,
    mut each: impl FnMut(&mut [u8]) -> io::Result<()>,
) -> io::Result<String> {
    let (mut hash, mut buffer) = (Sha256::new(), vec![0; 256 << 10]);
    loop {
        let n = match from.read(&mut buffer) {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            n => n?,
        };
        if n == 0 {
            return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect());
        }
        hash.update(&buffer[..n]);
        each(&mut buffer[..n])?;
    }
}

/// Moves a folder on the same drive. Fails when something has that name, and never copies and deletes instead.
pub fn place(from: &Path, to: &Path) -> io::Result<()> {
    harm::change()?;
    #[cfg(windows)]
    return patiently(|| files::move_new(from, to));
    #[cfg(not(windows))]
    {
        if is_there(to) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        fs::rename(from, to)
    }
}

/// A new folder. Fails when there is one.
pub fn make(path: &Path) -> io::Result<()> {
    harm::change()?;
    fs::create_dir(path)
}

pub fn make_all(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    harm::change()?;
    fs::create_dir_all(path)
}

/// A small file, all at once.
pub fn write(path: &Path, content: &str) -> io::Result<()> {
    harm::change()?;
    files::write_whole(path, content.as_bytes())
}

/// Removes a folder this program made. A link in it goes, what it shows stays.
pub fn discard(path: &Path) -> io::Result<()> {
    harm::change()?;
    match patiently(|| fs::remove_dir_all(path)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `[guid]::NewGuid()`: a name nothing else has, for folders both launchers make side by side.
pub fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    use std::hash::{BuildHasher, Hasher};
    let mut hash = Sha256::new();
    // The keys of a new `RandomState` come from the system's random numbers.
    let random = std::collections::hash_map::RandomState::new();
    hash.update(random.build_hasher().finish().to_le_bytes());
    hash.update(NEXT.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hash.update(std::process::id().to_le_bytes());
    hash.update(format!("{:?}", SystemTime::now()));
    let text: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    text[..32].to_owned()
}

/// The same with dashes.
fn dashed() -> String {
    let id = new_id();
    let parts = [&id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..]];
    parts.join("-")
}

/// A folder in which something is made ready beside the place it goes to. What is left in it goes with it.
pub struct Stage(PathBuf);

impl Stage {
    /// `name` is the prefix `jaxe.ps1` uses for this work, such as `.import-`.
    pub fn new(folder: &Path, name: &str) -> io::Result<Self> {
        make_all(folder)?;
        let path = folder.join(format!("{name}{}", dashed()));
        make(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Moves the folder itself into place.
    pub fn publish(self, to: &Path) -> io::Result<()> {
        // When it worked, there is nothing left for `drop` to remove.
        place(&self.0, to)
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = discard(&self.0);
    }
}

/// A folder beside `path` for what is set aside, as `<name><guid>`.
pub fn beside(path: &Path, name: &str) -> PathBuf {
    let own = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{own}{name}{}", dashed()))
}

/// Keeps other launchers, `jaxe.ps1` included, from changing the same saves: `.import.lock` in the title's folder.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    pub fn take(here: &Path) -> Done<Self> {
        make_all(here)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let taken = patiently(|| options.open(here.join(".import.lock")));
        match taken {
            #[cfg(not(windows))]
            Ok(file) if file.try_lock().is_err() => Err(text!("saves.locked").into()),
            Ok(file) => Ok(Self(file)),
            Err(e) if files::is_busy(&e) => Err(text!("saves.locked").into()),
            Err(e) => Err(e.into()),
        }
    }
}

/// Whether `path` is `folder` or in it, whatever links lead there and however they are spelled. Neither has to be there.
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    real(path).starts_with(real(folder))
}

/// The one spelling of a path, in lower case.
pub fn real(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    // Only what is there can be resolved, and that is spelled differently from what is not (`\\?\C:\`).
    let known = path.ancestors().find_map(|folder| {
        let rest = path.strip_prefix(folder).ok()?;
        Some(folder.canonicalize().ok()?.join(rest))
    });
    let real = known.unwrap_or(path);
    // Joining nothing leaves a separator at the end, which makes no difference between paths but does between texts.
    real.to_string_lossy()
        .to_lowercase()
        .trim_end_matches(['/', '\\'])
        .into()
}

/// Something has this name, if only a link that leads nowhere.
pub fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Damage on purpose: tests let any one change fail, or everything after it, or let a file arrive broken.
#[cfg(not(test))]
pub mod harm {
    use std::io::{self, Write};

    pub struct Harm;

    impl Harm {
        pub fn write(&self, to: &mut dyn Write, data: &mut [u8]) -> io::Result<()> {
            to.write_all(data)
        }
    }

    pub fn change() -> io::Result<()> {
        Ok(())
    }

    pub fn file() -> io::Result<Harm> {
        Ok(Harm)
    }
}

#[cfg(test)]
pub mod harm {
    use std::cell::Cell;
    use std::io::{self, Write};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Harm {
        None,
        /// The change fails, later ones work.
        Once,
        /// This change and the next one fail: also the first step of putting things back.
        Twice,
        /// This change and all after it fail, as on a drive that went away.
        Forever,
        /// The drive is full half way through a file; everything after works.
        Half,
        /// A file is written with a wrong byte and nobody says so.
        Wrong,
    }

    thread_local! {
        static PLAN: Cell<(usize, Harm)> = const { Cell::new((0, Harm::None)) };
        static SEEN: Cell<usize> = const { Cell::new(0) };
    }

    /// The `at`-th change from now, counted from 1, comes to harm.
    pub fn plan(at: usize, harm: Harm) {
        PLAN.set((at, harm));
        SEEN.set(0);
    }

    /// Takes the plan away, for work that a test does itself in between.
    pub fn pause() -> (usize, Harm) {
        PLAN.replace((0, Harm::None))
    }

    /// Whether the planned change came.
    pub fn came() -> bool {
        let (at, harm) = PLAN.replace((0, Harm::None));
        harm != Harm::None && SEEN.get() >= at
    }

    fn full() -> io::Error {
        io::Error::other("the drive is full")
    }

    fn next() -> Harm {
        SEEN.set(SEEN.get() + 1);
        let (at, harm) = PLAN.get();
        let more = match harm {
            Harm::Twice => 1,
            Harm::Forever => usize::MAX - at,
            _ => 0,
        };
        let now = (at..=at + more).contains(&SEEN.get());
        if now { harm } else { Harm::None }
    }

    pub fn change() -> io::Result<()> {
        match next() {
            Harm::None | Harm::Wrong => Ok(()),
            _ => Err(full()),
        }
    }

    pub fn file() -> io::Result<Harm> {
        match next() {
            Harm::Once | Harm::Twice | Harm::Forever => Err(full()),
            harm => Ok(harm),
        }
    }

    impl Harm {
        pub fn write(&self, to: &mut dyn Write, data: &mut [u8]) -> io::Result<()> {
            match self {
                Self::Half => {
                    to.write_all(&data[..data.len() / 2])?;
                    return Err(full());
                }
                Self::Wrong => data[0] ^= 1,
                _ => {}
            }
            to.write_all(data)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::harm::Harm;
    use super::*;
    use crate::files::TempDir;
    use crate::ui::{Console, Script, Stop};

    fn sample(name: &str) -> (TempDir, PathBuf, PathBuf) {
        let dir = TempDir::new(name).unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("a").join("to"));
        files::write_whole(&from.join("s").join("v1").join("0"), &[7; 1000]).unwrap();
        files::write_whole(&from.join("empty"), b"").unwrap();
        fs::create_dir(from.join("folder")).unwrap();
        (dir, from, to)
    }

    #[test]
    fn a_copy_has_every_file_folder_and_time() {
        let (_dir, from, to) = sample("copy");
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let file = File::options()
            .write(true)
            .open(from.join("s/v1/0"))
            .unwrap();
        file.set_modified(old).unwrap();
        copy(&from, &to, Links::Refuse, &Console).unwrap();
        assert_eq!(
            list(&from, Links::Refuse).unwrap(),
            list(&to, Links::Refuse).unwrap()
        );
        assert_eq!(fs::read(to.join("s/v1/0")).unwrap(), [7; 1000]);
        // Nothing that is there is copied over.
        assert!(copy(&from, &to, Links::Refuse, &Console).is_err());
    }

    #[test]
    fn a_copy_that_arrives_different_is_not_taken_for_one() {
        for harm in [Harm::Wrong, Harm::Half, Harm::Once] {
            let mut at = 0;
            loop {
                at += 1;
                let (_dir, from, to) = sample("wrong");
                harm::plan(at, harm);
                let result = copy(&from, &to, Links::Refuse, &Console);
                if !harm::came() {
                    result.unwrap();
                    break;
                }
                // Only a file with something in it can be wrong.
                let whole = fs::read(to.join("s/v1/0")).is_ok_and(|b| b == [7; 1000]);
                assert!(result.is_err() || whole, "{harm:?} {at}");
            }
            assert!(at > 5);
        }
    }

    #[test]
    fn cancelling_stops_a_copy() {
        let (_dir, from, to) = sample("cancel-copy");
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        assert_eq!(copy(&from, &to, Links::Refuse, &ui), Err(Stop::Cancelled));
    }

    #[test]
    fn a_move_never_lands_on_something() {
        let (dir, from, _) = sample("place");
        let taken = dir.path().join("taken");
        // Renaming a folder onto an empty one replaces it on some systems.
        fs::create_dir(&taken).unwrap();
        assert_eq!(
            place(&from, &taken).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert!(from.join("empty").is_file() && taken.is_dir());
    }

    #[test]
    fn a_lock_is_held_by_one_at_a_time() {
        let dir = TempDir::new("lock").unwrap();
        let lock = Lock::take(dir.path()).unwrap();
        assert!(Lock::take(dir.path()).is_err());
        drop(lock);
        Lock::take(dir.path()).unwrap();
    }

    #[test]
    fn ids_look_like_guids_and_differ() {
        let id = new_id();
        assert!(id.len() == 32 && id.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9')));
        assert_ne!(id, new_id());
        assert_eq!(dashed().len(), 36);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused_followed_for_own_saves_and_never_removed_through() {
        use std::os::unix::fs::symlink;
        let (dir, from, to) = sample("links");
        let other = dir.path().join("other");
        files::write_whole(&other.join("0"), b"linked").unwrap();
        symlink(&other, from.join("s").join("v2")).unwrap();
        assert!(copy(&from, &to, Links::Refuse, &Console).is_err());
        discard(&to).unwrap();
        copy(&from, &to, Links::Follow, &Console).unwrap();
        assert_eq!(fs::read(to.join("s/v2/0")).unwrap(), b"linked");
        assert!(!files::is_link(&to.join("s/v2")));
        discard(&from).unwrap();
        assert_eq!(fs::read(other.join("0")).unwrap(), b"linked");
        // One that shows a folder it is in would never end.
        symlink(&to, to.join("s").join("loop")).unwrap();
        assert!(list(&to, Links::Follow).is_err());
    }
}
