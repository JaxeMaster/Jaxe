//! XGameSave: the user's game saves, kept on the host under the title's
//! data directory, next to persistent local storage (`runtime::Title::
//! saves`), never in the cache. A provider is a folder per user and
//! service configuration, a container a folder in it.
//!
//! An update is all or nothing, as documented: each one writes a complete
//! new version of the container (`v<N>.new/`, unchanged blobs hard-linked
//! locally or copied from a linked version), flushed to disk, and one
//! directory rename commits it (`v<N>`). Use the newest complete version,
//! even if a later folder was only partly copied. Never mix blobs from
//! different versions.
//! Deleting a container renames it away first.
//!
//! Names are exact: a version's `manifest` holds the container's name, its
//! display name and the blob names (blob `i` is the file `i`), so case,
//! characters the host forbids, reserved device names and length never
//! reach a file name. A container's folder is its name made safe (and
//! shortened) plus a hash of the exact name, so names differing only in
//! case get different folders. Offline there is no cloud copy, so nothing
//! ever needs a sync.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{CString, c_char, c_void};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::xasync::{self, AsyncBlock, E_INVALIDARG};
use super::xgameruntime::{
    Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing, put, text,
};
use super::{storage, xuser};
use crate::runtime;

pub mod ps5;
pub(crate) mod slots;
mod startup;
use startup::StartupProfile;

pub const PROVIDER: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);
/// As the title (2026) asks for it; every slot it calls takes
/// the public API's arguments in the same order as under the provider's
/// own id (older titles).
pub const IID_2026: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

pub static OBJECT: Object = Object::new("game save", &VTABLE);
pub const INTERFACES: &[Interface] =
    &[(PROVIDER, PROVIDER, &OBJECT), (PROVIDER, IID_2026, &OBJECT)];

// The public API's error codes.
pub const INVALID_CONTAINER_NAME: HRESULT = 0x8083_0001_u32 as i32;
pub const NO_ACCESS: HRESULT = 0x8083_0002_u32 as i32;
pub const OUT_OF_LOCAL_STORAGE: HRESULT = 0x8083_0003_u32 as i32;
pub const UPDATE_TOO_BIG: HRESULT = 0x8083_0005_u32 as i32;
pub const QUOTA_EXCEEDED: HRESULT = 0x8083_0006_u32 as i32;
pub const BUFFER_TOO_SMALL: HRESULT = 0x8083_0007_u32 as i32;
pub const BLOB_NOT_FOUND: HRESULT = 0x8083_0008_u32 as i32;

/// Per user and title, as documented.
const QUOTA: u64 = 256 << 20;
/// What one update may write in all, as documented.
const MAX_UPDATE: usize = 16 << 20;
const MANIFEST: &str = "manifest";
/// Readable part of a container's folder name, at most.
const READABLE: usize = 100;

/// Every save operation, so none sees another's half-made version.
static SAVES: Mutex<()> = Mutex::new(());

fn saves_lock() -> std::sync::MutexGuard<'static, ()> {
    SAVES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Updates handed in and not yet written, by number, oldest first, and the next number
/// (background saves ported from a fork of this layer, GPL-3.0-or-later).
struct Turns {
    next: u64,
    waiting: std::collections::BTreeSet<u64>,
}

static TURNS: Mutex<Turns> = Mutex::new(Turns {
    next: 0,
    waiting: std::collections::BTreeSet::new(),
});
static TURN_ENDED: std::sync::Condvar = std::sync::Condvar::new();

fn turns() -> std::sync::MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

/// An update's place in the order the title handed them in; given up on drop.
struct Turn(u64);

impl Turn {
    fn take() -> Turn {
        let mut t = turns();
        let n = t.next;
        t.next += 1;
        t.waiting.insert(n);
        Turn(n)
    }

    fn wait(&self) {
        wait_before(self.0);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        turns().waiting.remove(&self.0);
        TURN_ENDED.notify_all();
    }
}

fn wait_before(n: u64) {
    let mut t = turns();
    while t.waiting.first().is_some_and(|&first| first < n) {
        t = TURN_ENDED.wait(t).unwrap_or_else(|e| e.into_inner());
    }
}

/// Waits until every save update handed in so far is written.
pub fn written() {
    let next = turns().next;
    wait_before(next);
}

/// [`written`] for a process that ends at once, a lost card's: for `limit` at most, as a
/// save can be stuck. False if one is still being written then.
pub fn written_within(limit: std::time::Duration) -> bool {
    let t = turns();
    let next = t.next;
    let (_t, wait) = TURN_ENDED
        .wait_timeout_while(t, limit, |t| {
            t.waiting.first().is_some_and(|&first| first < next)
        })
        .unwrap_or_else(|e| e.into_inner());
    !wait.timed_out()
}

/// Acquires [`saves_lock`] once every previously queued update is on disk.
fn settled() -> std::sync::MutexGuard<'static, ()> {
    written();
    saves_lock()
}

/// `name` as a file name: letters, digits, `-` and `_` stay, every other
/// byte becomes `%XX`. The result never contains a dot.
fn file_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The name behind a file name from [`file_name`]; `None` for other files.
fn decode(file: &str) -> Option<String> {
    if file.contains('.') {
        return None;
    }
    let mut out = Vec::new();
    let mut bytes = file.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// The container's folder: its name made safe, cut short, then `~` and a
/// hash of the exact name (64-bit FNV-1a, stable across builds).
fn container_dir(root: &Path, name: &str) -> PathBuf {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut readable = file_name(name);
    readable.truncate(READABLE); // ASCII only
    root.join(format!("{readable}~{hash:016x}"))
}

/// Documented: the path part (up to the last `/`) letters, digits, `_` and
/// `/`; the file part letters, digits, `_`, `.` and `-`, not empty, not
/// ending in `.`, no `..`; 256 characters at most.
fn valid_container(name: &str) -> bool {
    let (path, file) = name.rsplit_once('/').unwrap_or(("", name));
    name.len() <= 256
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/')
        && !file.is_empty()
        && !file.ends_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// A committed version of a container.
#[derive(Clone)]
struct Version {
    dir: PathBuf,
    /// A linked version or the local target of another version's link.
    linked: bool,
    /// Also counts newer entries we could not use. Never write over them.
    highest: u64,
    name: String,
    display: String,
    /// Blob names; blob `i` is the file `i`.
    blobs: Vec<String>,
    lengths: Vec<u64>,
}

impl Version {
    fn blob(&self, i: usize) -> PathBuf {
        self.dir.join(i.to_string())
    }

    fn sizes(&self) -> Vec<(String, u64)> {
        self.blobs
            .iter()
            .cloned()
            .zip(self.lengths.iter().copied())
            .collect()
    }
}

/// The manifest: length-prefixed strings (u32 LE): container name, display
/// name, then each blob name.
fn manifest(name: &str, display: &str, blobs: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in [name, display].into_iter().chain(blobs.iter().copied()) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    out
}

fn parse_manifest(bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        out.push(String::from_utf8(tail.get(..len)?.to_vec()).ok()?);
        rest = &tail[len..];
    }
    (out.len() >= 2).then_some(out)
}

/// Missing files can mean a partial copy. A sharing or permission error
/// must stop the operation instead of rolling back a complete save.
fn load_version(dir: PathBuf, highest: u64, linked: bool) -> std::io::Result<Option<Version>> {
    let bytes = match std::fs::read(dir.join(MANIFEST)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(mut names) = parse_manifest(&bytes) else {
        return Ok(None);
    };
    let blobs = names.split_off(2);
    let [name, display] =
        <[String; 2]>::try_from(names).expect("two names checked by parse_manifest");
    let mut lengths = Vec::with_capacity(blobs.len());
    for i in 0..blobs.len() {
        match std::fs::metadata(dir.join(i.to_string())) {
            Ok(info) if info.is_file() => lengths.push(info.len()),
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(Some(Version {
        dir,
        linked,
        highest,
        name,
        display,
        blobs,
        lengths,
    }))
}

/// Recovery ported from a fork of this layer (GPL-3.0-or-later). Only prune below a complete version.
fn current(dir: &Path) -> std::io::Result<Option<Version>> {
    latest(dir, true)
}

/// Browsing slot names must never clean up staged or older versions.
fn latest(dir: &Path, prune: bool) -> std::io::Result<Option<Version>> {
    let mut committed = Vec::new();
    let mut highest = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if prune && file.ends_with(".new") {
            // Another program may hold a file of it: that hides no save.
            let _ = std::fs::remove_dir_all(entry.path());
        } else if let Some(n) = file.strip_prefix('v').and_then(|n| n.parse::<u64>().ok())
            && n > 0
            && file == format!("v{n}")
        {
            highest = highest.max(n);
            let kind = entry.file_type()?;
            if kind.is_dir() || kind.is_symlink() {
                committed.push((n, kind.is_symlink()));
            }
        }
    }
    if highest == 0 {
        return Ok(None);
    }
    committed.sort_unstable();
    while let Some((number, linked)) = committed.pop() {
        let path = dir.join(format!("v{number}"));
        // DirEntry describes the link itself. Follow it only when checking
        // this candidate, so a stale older link cannot hide a newer save.
        if linked {
            match std::fs::metadata(&path) {
                Ok(info) if info.is_dir() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        if let Some(mut version) = load_version(path, highest, linked)? {
            // A complete manifest copied from a different slot cannot
            // authorize deleting the older versions in this one.
            if (linked || !committed.is_empty())
                && let Some(root) = dir.parent()
                && !container_dir(root, &version.name)
                    .as_os_str()
                    .eq_ignore_ascii_case(dir.as_os_str())
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "save container name mismatch",
                ));
            }
            if !prune {
                return Ok(Some(version));
            }
            // A junction can refer to an older sibling, or to this version.
            // Keep the latter alive across the next update, too.
            if !linked && committed.iter().any(|&(_, link)| link) {
                // If the target cannot be checked, keep the local copy.
                let here = version.dir.canonicalize();
                version.linked = committed.iter().any(|&(n, link)| {
                    if !link {
                        return false;
                    }
                    match (&here, dir.join(format!("v{n}")).canonicalize()) {
                        (Ok(here), Ok(to)) => to.as_os_str().eq_ignore_ascii_case(here.as_os_str()),
                        (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => false,
                        _ => true,
                    }
                });
            } else if !linked {
                for (old, _) in committed {
                    // As above; what is left goes at a later look.
                    let _ = std::fs::remove_dir_all(dir.join(format!("v{old}")));
                }
            }
            return Ok(Some(version));
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "no complete save version",
    ))
}

/// The version of container `name` in `dir`; none for a missing container
/// or another name that hashes alike.
fn current_named(dir: &Path, name: &str) -> std::io::Result<Option<Version>> {
    match current(dir) {
        Ok(v) => Ok(v.filter(|v| v.name == name)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A blob of a new version: new data, or the previous version's file.
enum Source<'a> {
    Data(&'a [u8]),
    Kept(PathBuf),
    Shared(PathBuf),
}

// Retry the whole unpublished generation. Reusing an incomplete staged file
// could publish a short write. The caller still owns the same slot lock.
fn retry_commit<T>(
    mut attempt: impl FnMut() -> std::io::Result<T>,
    mut sleep: impl FnMut(std::time::Duration),
) -> std::io::Result<T> {
    for ms in [25, 50, 100, 200] {
        match attempt() {
            #[cfg(windows)]
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                sleep(std::time::Duration::from_millis(ms));
            }
            result => return result,
        }
    }
    attempt()
}

/// Writes version `number` of the container in `dir` and commits it.
fn commit(
    dir: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
) -> std::io::Result<()> {
    retry_commit(
        || commit_once(dir, number, name, display, blobs),
        std::thread::sleep,
    )
}

fn commit_once(
    dir: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
) -> std::io::Result<()> {
    let staged = dir.join(format!("v{number}.new"));
    if staged.exists() {
        std::fs::remove_dir_all(&staged)?;
    }
    std::fs::create_dir_all(&staged)?;
    let write = |path: PathBuf, data: &[u8]| -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        file.write_all(data)?;
        file.sync_all()
    };
    for (i, (_, source)) in blobs.iter().enumerate() {
        let path = staged.join(i.to_string());
        match source {
            Source::Data(data) => write(path, data)?,
            // A sync tool can modify the source file in place after commit.
            Source::Shared(from) => std::fs::copy(from, &path).map(drop)?,
            // Files are never changed in place, so sharing one is safe.
            Source::Kept(from) => {
                std::fs::hard_link(from, &path).or_else(|_| std::fs::copy(from, &path).map(drop))?
            }
        }
    }
    let names: Vec<&str> = blobs.iter().map(|(n, _)| *n).collect();
    write(staged.join(MANIFEST), &manifest(name, display, &names))?;
    std::fs::rename(&staged, dir.join(format!("v{number}")))?;
    Ok(())
}

/// The containers under a provider's root, by exact name; containers in
/// the old one-file-per-blob layout are converted first.
fn containers(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        if !path.is_dir() {
            continue;
        }
        if file.ends_with(".gone") {
            let _ = std::fs::remove_dir_all(&path);
        } else if file.contains('~') {
            // A copy made by hand has the manifest of the save it was made
            // from, which is only ever read under its own folder name.
            if let Ok(Some(v)) = current(&path)
                && container_dir(root, &v.name)
                    .as_os_str()
                    .eq_ignore_ascii_case(path.as_os_str())
            {
                out.push((v.name, path));
            }
        } else if let Some(name) = decode(&file)
            && !made_by_hand(root, &name, &path)
            && let Some(dir) = migrate(root, &name, &path)
        {
            out.push((name, dir));
        }
    }
    out.sort();
    out
}

/// Whether a folder is the player's own, not a container of the old layout:
/// it has no `.display` file, and it is empty, holds something that layout
/// never had (a folder, another kind of name, a version's manifest), or is
/// named like a save there is. Moving it would delete it.
fn made_by_hand(root: &Path, name: &str, folder: &Path) -> bool {
    if folder.join(".display").is_file() {
        return false;
    }
    let taken = !matches!(current_named(&container_dir(root, name), name), Ok(None));
    let own = taken
        || std::fs::read_dir(folder).is_ok_and(|entries| {
            let mut empty = true;
            let foreign = entries.flatten().any(|e| {
                empty = false;
                let file = e.file_name();
                e.path().is_dir() || file == MANIFEST || file.to_str().and_then(decode).is_none()
            });
            empty || foreign
        });
    if own {
        tracing::warn!(folder = %folder.display(), "game save: not a save's folder, left alone");
    }
    own
}

/// Moves a container of the old layout (blob files named by encoded name,
/// a `.display` file) into a committed version, then removes it.
fn migrate(root: &Path, name: &str, old: &Path) -> Option<PathBuf> {
    let dir = container_dir(root, name);
    let done = current_named(&dir, name).ok()?.is_some(); // a crash after the commit
    if !done {
        // Every blob is read or nothing is moved: a blob left out here would
        // be deleted with the old folder below, now or at a later open. What
        // cannot be read now (another program holds it) stays where it is.
        let refused = |what: &Path, e: std::io::Error| -> Option<PathBuf> {
            tracing::warn!(
                container = name,
                file = %what.display(),
                %e,
                "game save: not moved to the versioned layout yet"
            );
            None
        };
        let display = match std::fs::read_to_string(old.join(".display")) {
            Ok(display) => display,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return refused(&old.join(".display"), e),
        };
        let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
        for entry in std::fs::read_dir(old).ok()? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => return refused(old, e),
            };
            let Some(blob) = entry.file_name().to_str().and_then(decode) else {
                continue;
            };
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            match std::fs::read(entry.path()) {
                Ok(data) => blobs.push((blob, data)),
                Err(e) => return refused(&entry.path(), e),
            }
        }
        blobs.sort();
        let sources: Vec<_> = blobs
            .iter()
            .map(|(n, d)| (n.as_str(), Source::Data(d)))
            .collect();
        commit(&dir, 1, name, &display, &sources).ok()?;
    }
    std::fs::remove_dir_all(old).ok()?;
    tracing::debug!(container = name, "game save: moved to the versioned layout");
    Some(dir)
}

fn used_bytes(root: &Path) -> u64 {
    containers(root)
        .iter()
        .filter_map(|(name, dir)| current_named(dir, name).ok().flatten())
        .map(|v| v.sizes().iter().map(|(_, size)| size).sum::<u64>())
        .sum()
}

pub(crate) mod sessions;

#[derive(Clone)]
struct Provider {
    root: PathBuf,
    startup: StartupProfile,
}
struct Container {
    name: String,
    dir: PathBuf,
    startup: StartupProfile,
}
#[derive(Clone)]
struct Update {
    generation: u64,
    name: String,
    dir: PathBuf,
    startup: StartupProfile,
    display: Option<String>,
    /// Blob writes (`Some`) and deletions (`None`), in order.
    changes: Vec<(String, Option<Vec<u8>>)>,
}

/// A handle we gave out.
fn get<'a, T>(handle: *const T) -> Option<&'a T> {
    // SAFETY: handles are boxes we created and the title has not closed.
    unsafe { handle.as_ref() }
}
fn give<T>(value: T) -> *mut T {
    Box::into_raw(Box::new(value))
}
fn take<T>(handle: *mut T) {
    if !handle.is_null() {
        // SAFETY: as in `get`; closing ends the handle.
        drop(unsafe { Box::from_raw(handle) });
    }
}

impl Provider {
    /// The provider for the only user and `config` (the service
    /// configuration id), under `saves`. An empty id names no
    /// configuration, like none: as a folder name it would be the user's
    /// folder itself, where the other configurations' folders are.
    fn open(saves: &Path, config: Option<&str>) -> Result<Provider, HRESULT> {
        let config = config.filter(|c| !c.is_empty()).unwrap_or("default");
        let account = PathBuf::from(format!("{:016X}", xuser::XUID)).join(file_name(config));
        let root = saves.join(&account);
        std::fs::create_dir_all(&root).map_err(|_| NO_ACCESS)?;
        let _saves = settled();
        containers(&root); // converts old containers now
        let startup = std::env::var_os("JAXE_STARTUP_PROFILE")
            .filter(|path| !path.is_empty())
            .map(|path| StartupProfile::load(&root, &PathBuf::from(path).join(account)))
            .unwrap_or_default();
        Ok(Provider { root, startup })
    }

    fn remaining(&self) -> u64 {
        let _saves = settled();
        remaining(&self.root)
    }

    fn container(&self, name: &str) -> Container {
        Container {
            name: name.to_owned(),
            dir: container_dir(&self.root, name),
            startup: self.startup.clone(),
        }
    }
}

/// Quota left under a provider's root, or less if the host disk is fuller.
fn remaining(root: &Path) -> u64 {
    QUOTA
        .saturating_sub(used_bytes(root))
        .min(storage::disk_free(root))
}

/// Why an update writing `written` bytes, `replaced` of them over blobs it
/// replaces, does not fit: past the per-user quota (`used` bytes kept), or
/// past the host disk's `free` bytes, which is not the user's quota (the
/// new version is written before the old one goes, so nothing it replaces
/// counts there).
fn no_room(written: u64, replaced: u64, used: u64, free: u64) -> Option<HRESULT> {
    if written > QUOTA.saturating_sub(used) + replaced {
        Some(QUOTA_EXCEEDED)
    } else if written > free {
        Some(OUT_OF_LOCAL_STORAGE)
    } else {
        None
    }
}

fn io_error(dir: &Path, e: &std::io::Error) -> HRESULT {
    tracing::warn!(dir = %dir.display(), %e, "game save: failed");
    if e.kind() == std::io::ErrorKind::StorageFull {
        OUT_OF_LOCAL_STORAGE
    } else {
        NO_ACCESS
    }
}

impl Update {
    /// Applies the update as one new version of the container.
    fn submit(&self) -> HRESULT {
        let _saves = saves_lock();
        if !sessions::can_write(&self.dir, self.generation) {
            return NO_ACCESS;
        }
        let current = match retry_commit(|| current(&self.dir), std::thread::sleep) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return io_error(&self.dir, &e),
        };
        if current.as_ref().is_some_and(|v| v.name != self.name) {
            // Another container's name hashes alike: never mix the two.
            return NO_ACCESS;
        }
        // The blobs after the update: name → new data or the kept file.
        let mut blobs: Vec<(&str, Source<'_>)> = current
            .iter()
            .flat_map(|v| {
                let kept = v.blobs.iter().enumerate();
                kept.map(|(i, n)| {
                    let source = if v.linked {
                        Source::Shared(v.blob(i))
                    } else {
                        Source::Kept(v.blob(i))
                    };
                    (n.as_str(), source)
                })
            })
            .collect();
        // A partial first write keeps the other profile blobs. Copy their bytes:
        // nothing in a writable save may be hard-linked to the release package.
        let fallback = if current.is_none() {
            self.startup.get(&self.dir, &self.name)
        } else {
            None
        };
        let initial;
        if let Some(v) = &fallback {
            initial = match read_version(v, None) {
                Ok(data) => data,
                Err(hr) => return hr,
            };
            for (name, bytes) in &initial {
                blobs.push((name, Source::Data(bytes)));
            }
        }
        for (name, data) in &self.changes {
            blobs.retain(|(n, _)| n != name);
            if let Some(data) = data {
                blobs.push((name, Source::Data(data)));
            }
        }
        blobs.sort_by(|a, b| a.0.cmp(b.0));
        let written: usize = blobs
            .iter()
            .map(|(_, s)| match s {
                Source::Data(d) => d.len(),
                Source::Kept(_) | Source::Shared(_) => 0,
            })
            .sum();
        if written > MAX_UPDATE {
            return UPDATE_TOO_BIG;
        }
        let replaced: u64 = current.as_ref().map_or(0, |v| {
            let sizes = v.sizes();
            let changed = sizes
                .iter()
                .filter(|(n, _)| self.changes.iter().any(|(c, _)| c == n));
            changed.map(|(_, size)| size).sum()
        });
        let root = self.dir.parent().unwrap_or(&self.dir);
        let free = storage::disk_free(root);
        if let Some(hr) = no_room(written as u64, replaced, used_bytes(root), free) {
            return hr;
        }
        let display = self.display.as_deref();
        let display = display.or(current
            .as_ref()
            .or(fallback.as_ref())
            .map(|v| v.display.as_str()));
        let Some(number) = current
            .as_ref()
            .map_or(Some(1), |v| v.highest.checked_add(1))
        else {
            return NO_ACCESS;
        };
        if let Err(e) = commit(&self.dir, number, &self.name, display.unwrap_or(""), &blobs) {
            return io_error(&self.dir, &e);
        }
        self.startup.forget(&self.name);
        // Only local, unshared versions are ours to remove.
        if let Some(old) = &current
            && !old.linked
        {
            let _ = std::fs::remove_dir_all(&old.dir);
        }
        S_OK
    }
}

/// A blob of the old layout that cannot be read now (another program
/// holds it open) stops the move: the old folder stays as it is, and the
/// move is made whole at a later open. Before, the blob was left out of the
/// new version, and the next open deleted the old folder with it.
#[cfg(all(test, windows))]
#[test]
fn a_blob_that_cannot_be_read_is_not_lost_when_the_old_layout_is_moved() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("jaxe-migrate-{}-{unique}", std::process::id()));
    let old = root.join(file_name("slot"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(file_name("a")), b"first").unwrap();
    std::fs::write(old.join(file_name("b")), b"second").unwrap();
    std::fs::write(old.join(".display"), b"Slot").unwrap();
    {
        // Open with no sharing, as a scanner or a backup tool may hold it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(old.join(file_name("b")));
        let _held = held.unwrap();
        let _ = migrate(&root, "slot", &old);
    }
    let found = containers(&root);
    let c = Container {
        dir: container_dir(&root, "slot"),
        name: "slot".into(),
        startup: StartupProfile::default(),
    };
    let blobs = read(&c, None);
    let _ = std::fs::remove_dir_all(&root);
    let blobs = blobs.expect("the container is there");
    let names: Vec<&str> = blobs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(blobs[1].1, b"second");
    assert_eq!(found.len(), 1, "{found:?}");
}

/// Deletes a container: renamed away (one step), then removed.
fn delete(provider: &Provider, name: &str) -> HRESULT {
    let _saves = settled();
    let dir = container_dir(&provider.root, name);
    if !sessions::can_delete(&dir) {
        return NO_ACCESS;
    }
    match current_named(&dir, name) {
        Ok(Some(_)) => {}
        Ok(None) => {
            provider.startup.forget(name);
            return S_OK;
        }
        Err(e) => return io_error(&dir, &e),
    }
    let gone = dir.with_extension("gone");
    let _ = std::fs::remove_dir_all(&gone);
    if let Err(e) = std::fs::rename(&dir, &gone) {
        return io_error(&dir, &e);
    }
    let _ = std::fs::remove_dir_all(&gone);
    provider.startup.forget(name);
    S_OK
}

impl Container {
    fn version(&self) -> std::io::Result<Option<Version>> {
        Ok(current_named(&self.dir, &self.name)?
            .or_else(|| self.startup.get(&self.dir, &self.name)))
    }
}

/// Read without acknowledging delivery to a title in the fixture.
#[cfg(test)]
fn read(c: &Container, names: Option<Vec<String>>) -> Result<Vec<(String, Vec<u8>)>, HRESULT> {
    read_for_delivery(c, names).map(|(blobs, _)| blobs)
}

fn read_for_delivery(
    c: &Container,
    names: Option<Vec<String>>,
) -> Result<(Vec<(String, Vec<u8>)>, Option<u64>), HRESULT> {
    let _saves = settled();
    let (current, epoch) = sessions::route(c);
    let c = current.as_ref().unwrap_or(c);
    let version = c
        .version()
        .map_err(|e| io_error(&c.dir, &e))?
        .ok_or(BLOB_NOT_FOUND)?;
    let blobs = read_version(&version, names)?;
    let delivery = (epoch != 0 && c.name.starts_with("SARC")
        && blobs.iter().any(|(key, data)| key == "Save Game Data" && !data.is_empty()))
        .then_some(epoch);
    if c.name.starts_with("SARC") && blobs.iter().any(|(name, _)| name == "Save Game Header") {
        crate::settings::story_read(&c.dir, &c.name);
    }
    Ok((blobs, delivery))
}

fn read_version(
    version: &Version,
    names: Option<Vec<String>>,
) -> Result<Vec<(String, Vec<u8>)>, HRESULT> {
    let names = names.unwrap_or_else(|| version.blobs.clone());
    names
        .into_iter()
        .map(|name| {
            let i = version
                .blobs
                .iter()
                .position(|b| *b == name)
                .ok_or(BLOB_NOT_FOUND)?;
            let data = std::fs::read(version.blob(i)).map_err(|e| io_error(&version.dir, &e))?;
            Ok((name, data))
        })
        .collect()
}

/// One blob as the public API lays it out: name, size, data.
const BLOB: usize = 24;

/// Blobs laid out as the title reads them: the blob array, then each name
/// (NUL-terminated) and its data, with pointers `base` plus offset.
fn layout(blobs: &[(String, Vec<u8>)], base: usize) -> Vec<u8> {
    let mut out = vec![0u8; blobs.len() * BLOB];
    for (i, (name, data)) in blobs.iter().enumerate() {
        let name_at = base + out.len();
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        let data_at = base + out.len();
        out.extend_from_slice(data);
        let entry = &mut out[i * BLOB..(i + 1) * BLOB];
        entry[..8].copy_from_slice(&name_at.to_le_bytes());
        entry[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        entry[16..].copy_from_slice(&data_at.to_le_bytes());
    }
    out
}

/// The names a title passes (`count` strings, or all blobs if null).
fn names(names: *const *const c_char, count: u32) -> Option<Vec<String>> {
    if names.is_null() {
        return None;
    }
    // SAFETY: the title passes `count` strings.
    let names = unsafe { std::slice::from_raw_parts(names, count as usize) };
    Some(names.iter().map(|&n| text(n).unwrap_or_default()).collect())
}

type This = *const Object;
type ContainerCallback = extern "system" fn(*const ContainerInfo, *mut c_void) -> bool;
type BlobCallback = extern "system" fn(*const BlobInfo, *mut c_void) -> bool;

#[repr(C)]
pub struct ContainerInfo {
    pub name: *const c_char,
    pub display_name: *const c_char,
    pub blob_count: u32,
    pub total_size: u64,
    pub last_modified: i64,
    pub needs_sync: bool,
}

#[repr(C)]
pub struct BlobInfo {
    pub name: *const c_char,
    pub size: u32,
}

/// Calls `callback` with the information of each container that passes
/// `keep` until it returns false; never under our lock (it may call us).
fn report(
    provider: &Provider,
    keep: impl Fn(&str) -> bool,
    context: *mut c_void,
    callback: ContainerCallback,
) {
    let infos: Vec<(CString, CString, u32, u64, i64)> = {
        let _saves = settled();
        containers(&provider.root)
            .into_iter()
            .filter(|(name, _)| keep(name))
            .filter_map(|(name, dir)| current_named(&dir, &name).ok().flatten())
            .chain(
                provider
                    .startup
                    .visible(&provider.root)
                    .filter(|v| keep(&v.name)),
            )
            .map(|v| {
                let modified = std::fs::metadata(v.dir.join(MANIFEST))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                let size = v.sizes().iter().map(|(_, s)| s).sum();
                let count = v.blobs.len() as u32;
                (cstring(&v.name), cstring(&v.display), count, size, modified)
            })
            .collect()
    };
    for (name, display, blob_count, total_size, last_modified) in &infos {
        let info = ContainerInfo {
            name: name.as_ptr(),
            display_name: display.as_ptr(),
            blob_count: *blob_count,
            total_size: *total_size,
            last_modified: *last_modified,
            needs_sync: false,
        };
        if !callback(&info, context) {
            break;
        }
    }
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

static INIT: u8 = 0;
static QUOTA_CALL: u8 = 0;
static DELETE: u8 = 0;
static READ: u8 = 0;
static SUBMIT: u8 = 0;

extern "system" fn initialize_async(
    _: This,
    _user: *const c_void,
    config: *const c_char,
    _sync_on_demand: bool,
    block: *mut AsyncBlock,
) -> HRESULT {
    let saves = runtime::title().saves();
    let result = if saves.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        Err(NO_ACCESS)
    } else {
        Provider::open(&saves, text(config).as_deref()).map(|p| {
            sessions::register(&p);
            xasync::bytes(give(p))
        })
    };
    xasync::finished_with(block, (&raw const INIT).cast(), result)
}
extern "system" fn initialize_result(
    _: This,
    block: *mut AsyncBlock,
    out: *mut *mut Provider,
) -> HRESULT {
    xasync::result(block, (&raw const INIT).cast(), out)
}
extern "system" fn close_provider(_: This, provider: *mut Provider) {
    take(provider);
}

extern "system" fn quota_async(
    _: This,
    provider: *const Provider,
    block: *mut AsyncBlock,
) -> HRESULT {
    let result = get(provider)
        .ok_or(E_INVALIDARG)
        .map(|p| xasync::bytes(sessions::active(p).remaining() as i64));
    xasync::finished_with(block, (&raw const QUOTA_CALL).cast(), result)
}
extern "system" fn quota_result(_: This, block: *mut AsyncBlock, out: *mut i64) -> HRESULT {
    xasync::result(block, (&raw const QUOTA_CALL).cast(), out)
}

extern "system" fn delete_async(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    block: *mut AsyncBlock,
) -> HRESULT {
    let hr = match (get(provider), text(name)) {
        (Some(p), Some(name)) if valid_container(&name) => delete(&sessions::active(p), &name),
        (Some(_), Some(_)) => INVALID_CONTAINER_NAME,
        _ => E_INVALIDARG,
    };
    xasync::finished(block, (&raw const DELETE).cast(), hr)
}
extern "system" fn delete_result(_: This, block: *mut AsyncBlock) -> HRESULT {
    let none = std::ptr::null_mut();
    xasync::XAsyncGetResult(block, (&raw const DELETE).cast(), 0, none, none.cast())
}

/// Reports the container if it exists; a missing one is no error, the
/// callback just does not run.
extern "system" fn container_info(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> HRESULT {
    let (Some(p), Some(name), Some(callback)) = (get(provider), text(name), callback) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    report(&sessions::active(p), |n| n == name, context, callback);
    S_OK
}

extern "system" fn enumerate_containers(
    _: This,
    provider: *const Provider,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> HRESULT {
    let (Some(p), Some(callback)) = (get(provider), callback) else {
        return E_INVALIDARG;
    };
    report(&sessions::active(p), |_| true, context, callback);
    S_OK
}

/// The container exists once an update to it is submitted.
extern "system" fn create_container(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    out: *mut *mut Container,
) -> HRESULT {
    let (Some(p), Some(name)) = (get(provider), text(name)) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    put(out, give(sessions::active(p).container(&name)))
}
extern "system" fn close_container(_: This, container: *mut Container) {
    take(container);
}

extern "system" fn enumerate_blobs(
    _: This,
    container: *const Container,
    prefix: *const c_char,
    context: *mut c_void,
    callback: Option<BlobCallback>,
) -> HRESULT {
    let (Some(c), Some(callback)) = (get(container), callback) else {
        return E_INVALIDARG;
    };
    let prefix = text(prefix).unwrap_or_default();
    let blobs = {
        let _saves = settled();
        let (current, _) = sessions::route(c);
        let version = current.as_ref().unwrap_or(c).version().ok().flatten();
        version.map(|v| v.sizes()).unwrap_or_default()
    };
    for (name, size) in blobs.into_iter().filter(|(n, _)| n.starts_with(&prefix)) {
        let name = cstring(&name);
        let info = BlobInfo {
            name: name.as_ptr(),
            size: size as u32,
        };
        if !callback(&info, context) {
            break;
        }
    }
    S_OK
}

extern "system" fn read_blobs(
    _: This,
    container: *const Container,
    blob_names: *const *const c_char,
    count: *mut u32,
    size: usize,
    out: *mut u8,
) -> HRESULT {
    let Some(c) = get(container) else {
        return E_INVALIDARG;
    };
    // SAFETY: the title passes its count.
    let wanted = unsafe { count.as_ref() }.copied().unwrap_or(0);
    let (blobs, delivery) = match read_for_delivery(c, names(blob_names, wanted)) {
        Ok(blobs) => blobs,
        Err(hr) => return hr,
    };
    let bytes = layout(&blobs, out as usize);
    if out.is_null() || size < bytes.len() {
        return BUFFER_TOO_SMALL;
    }
    // SAFETY: the buffer holds `size` bytes, checked above.
    unsafe { out.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    let hr = put(count, blobs.len() as u32);
    if hr == S_OK {
        if let Some(epoch) = delivery {
            sessions::loaded(epoch);
        }
    }
    hr
}

/// Read at once; the result holds the layout with pointers relative to the
/// title's buffer, fixed up when the title takes it.
extern "system" fn read_async(
    _: This,
    container: *const Container,
    blob_names: *const *const c_char,
    count: u32,
    block: *mut AsyncBlock,
) -> HRESULT {
    let mut delivered: Option<Box<dyn FnOnce() + Send>> = None;
    let result = match get(container) {
        Some(c) => read_for_delivery(c, names(blob_names, count)).map(|(blobs, delivery)| {
            if let Some(epoch) = delivery {
                delivered = Some(Box::new(move || sessions::loaded(epoch)));
            }
            layout(&blobs, 0)
        }),
        None => Err(E_INVALIDARG),
    };
    xasync::finished_with_delivery(block, (&raw const READ).cast(), result, delivered)
}
extern "system" fn read_result(
    _: This,
    block: *mut AsyncBlock,
    size: usize,
    out: *mut u8,
    count: *mut u32,
) -> HRESULT {
    let mut used = 0;
    let hr = xasync::XAsyncGetResult(block, (&raw const READ).cast(), size, out.cast(), &mut used);
    // The documented error for a small buffer; the result stays for a
    // retry with a larger one.
    if hr == xasync::E_NOT_SUFFICIENT_BUFFER {
        return BUFFER_TOO_SMALL;
    }
    if hr < 0 {
        return hr;
    }
    // The first name follows the blob array, so its offset gives the count.
    let blobs = if used == 0 {
        0
    } else {
        // SAFETY: the result holds at least one blob entry.
        unsafe { out.cast::<usize>().read_unaligned() / BLOB }
    };
    for i in 0..blobs {
        for field in [0, 16] {
            // SAFETY: within the blob array just written.
            unsafe {
                let p = out.add(i * BLOB + field).cast::<usize>();
                p.write_unaligned(p.read_unaligned() + out as usize);
            }
        }
    }
    put(count, blobs as u32)
}

extern "system" fn create_update(
    _: This,
    container: *const Container,
    display: *const c_char,
    out: *mut *mut Update,
) -> HRESULT {
    let Some(c) = get(container) else {
        return E_INVALIDARG;
    };
    let (current, generation) = sessions::route(c);
    let c = current.as_ref().unwrap_or(c);
    put(
        out,
        give(Update {
            generation,
            name: c.name.clone(),
            dir: c.dir.clone(),
            startup: c.startup.clone(),
            display: text(display),
            changes: Vec::new(),
        }),
    )
}
extern "system" fn close_update(_: This, update: *mut Update) {
    take(update);
}

extern "system" fn write_blob(
    _: This,
    update: *mut Update,
    name: *const c_char,
    data: *const u8,
    size: usize,
) -> HRESULT {
    // SAFETY: a handle we gave out; the title does not use it concurrently.
    let (Some(update), Some(name)) = (unsafe { update.as_mut() }, text(name)) else {
        return E_INVALIDARG;
    };
    if name.is_empty() || (data.is_null() && size > 0) {
        return E_INVALIDARG;
    }
    if size > MAX_UPDATE {
        return UPDATE_TOO_BIG;
    }
    let data = if size == 0 {
        Vec::new()
    } else {
        // SAFETY: the title passes `size` bytes.
        unsafe { std::slice::from_raw_parts(data, size) }.to_vec()
    };
    update.changes.push((name, Some(data)));
    S_OK
}

extern "system" fn delete_blob(_: This, update: *mut Update, name: *const c_char) -> HRESULT {
    // SAFETY: as in `write_blob`.
    match (unsafe { update.as_mut() }, text(name)) {
        (Some(update), Some(name)) if !name.is_empty() => {
            update.changes.push((name, None));
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

extern "system" fn submit_async(_: This, update: *const Update, block: *mut AsyncBlock) -> HRESULT {
    let identity = (&raw const SUBMIT).cast();
    // Clone so closing the Update handle immediately after submit_async stays safe.
    let Some(update) = get(update).cloned() else {
        return xasync::finished(block, identity, E_INVALIDARG);
    };
    if !async_saves() {
        return xasync::finished(block, identity, write(&update));
    }
    let turn = Turn::take();
    xasync::pending_with(block, identity, move || {
        turn.wait();
        let hr = write(&update);
        drop(turn);
        if hr < 0 { Err(hr) } else { Ok(Vec::new()) }
    })
}

fn write(update: &Update) -> HRESULT {
    let started = std::time::Instant::now();
    let hr = update.submit();
    tracing::info!(
        ms = started.elapsed().as_millis() as u64,
        result = format_args!("{hr:#x}"),
        in_background = async_saves(),
        "game save: update written"
    );
    hr
}

/// `JAXE_ASYNC_SAVES` (on unless `0`): writes save updates on our async worker
/// instead of stalling the title's thread on disk flushes.
fn async_saves() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("JAXE_ASYNC_SAVES")
            .ok()
            .is_none_or(|v| v.trim() != "0")
    })
}
extern "system" fn submit_result(_: This, block: *mut AsyncBlock) -> HRESULT {
    let none = std::ptr::null_mut();
    xasync::XAsyncGetResult(block, (&raw const SUBMIT).cast(), 0, none, none.cast())
}

static VTABLE: Methods<30> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),         // 0x18 initialize (blocking)
    initialize_async as *const (),     // 0x20
    initialize_result as *const (),    // 0x28
    close_provider as *const (),       // 0x30
    missing::<7> as *const (),         // 0x38 remaining quota (blocking)
    quota_async as *const (),          // 0x40
    quota_result as *const (),         // 0x48
    missing::<10> as *const (),        // 0x50 delete (blocking)
    delete_async as *const (),         // 0x58
    delete_result as *const (),        // 0x60
    container_info as *const (),       // 0x68
    enumerate_containers as *const (), // 0x70
    missing::<15> as *const (),        // 0x78 by name prefix
    create_container as *const (),     // 0x80
    close_container as *const (),      // 0x88
    missing::<18> as *const (),        // 0x90 all blob info
    enumerate_blobs as *const (),      // 0x98 by name prefix
    read_blobs as *const (),           // 0xa0
    read_async as *const (),           // 0xa8
    read_result as *const (),          // 0xb0
    create_update as *const (),        // 0xb8
    close_update as *const (),         // 0xc0
    write_blob as *const (),           // 0xc8
    delete_blob as *const (),          // 0xd0
    missing::<27> as *const (),        // 0xd8 submit (blocking)
    submit_async as *const (),         // 0xe0
    submit_result as *const (),        // 0xe8
]);

#[cfg(test)]
mod recovery_tests {
    #[test]
    #[cfg(windows)]
    fn persistent_locks_have_bounded_backoff_and_disk_full_fails_immediately() {
        for code in [5, 32, 33, 112, 183] {
            let mut attempts = 0;
            let mut backoff = 0;
            let err = super::retry_commit(
                || {
                    attempts += 1;
                    Err::<(), _>(std::io::Error::from_raw_os_error(code))
                },
                |delay| backoff += delay.as_millis(),
            )
            .unwrap_err();
            assert_eq!(err.raw_os_error(), Some(code));
            assert_eq!(
                (attempts, backoff),
                if code < 100 { (5, 375) } else { (1, 0) }
            );
        }
    }

    use super::*;
    use std::fs;

    pub(super) fn with_slot(test: fn(&Container)) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("jaxe-recovery-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let slot = Container {
            name: "SARC0001".into(),
            dir: container_dir(&root, "SARC0001"),
            startup: StartupProfile::default(),
        };
        commit(
            &slot.dir,
            6,
            &slot.name,
            "manual",
            &[("story", Source::Data(b"old"))],
        )
        .unwrap();
        let result = std::panic::catch_unwind(|| test(&slot));
        fs::remove_dir_all(&root).unwrap();
        if let Err(cause) = result {
            std::panic::resume_unwind(cause);
        }
    }

    fn update(slot: &Container) -> HRESULT {
        Update {
            generation: 0,
            name: slot.name.clone(),
            dir: slot.dir.clone(),
            startup: slot.startup.clone(),
            display: None,
            changes: vec![("extra".into(), Some(b"new".to_vec()))],
        }
        .submit()
    }

    #[cfg(windows)]
    #[test]
    fn temporary_staging_lock_publishes_one_complete_save_after_release() {
        use std::os::windows::fs::OpenOptionsExt as _;
        with_slot(|slot| {
            let stage = slot.dir.join("v7.new");
            fs::create_dir(&stage).unwrap();
            let held = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .share_mode(0)
                .open(stage.join("lock"))
                .unwrap();
            let release = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(55));
                drop(held);
            });
            let result = update(slot);
            release.join().unwrap();
            assert_eq!(result, S_OK);
            let data = read(slot, None).unwrap();
            assert!(data.contains(&("story".into(), b"old".to_vec())));
            assert!(data.contains(&("extra".into(), b"new".to_vec())));
            assert!(slot.dir.join("v7/manifest").is_file());
            assert!(!stage.exists() && !slot.dir.join("v8").exists());
        });
    }

    // A directory junction works without Developer Mode or elevated symlink rights.
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg("New-Item -ItemType Junction -Path $env:JAXE_LINK -Target $env:JAXE_TARGET -ErrorAction Stop")
            .env("JAXE_LINK", link)
            .env("JAXE_TARGET", target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    #[test]
    fn newer_linked_version_supplies_the_read_and_next_update() {
        with_slot(|slot| {
            let dir = &slot.dir;
            let shared = dir.parent().unwrap().join("shared.save");
            commit(
                dir,
                7,
                &slot.name,
                "linked",
                &[("story", Source::Data(b"latest"))],
            )
            .unwrap();
            fs::rename(dir.join("v7"), &shared).unwrap();
            junction(&dir.join("v7"), &shared);
            assert_eq!(
                read(slot, None).unwrap(),
                [("story".into(), b"latest".to_vec())]
            );
            assert_eq!(update(slot), S_OK);
            assert!(dir.join("v8/manifest").is_file());
            assert_eq!(current(dir).unwrap().unwrap().display, "linked");
            assert!(dir.join("v7").is_symlink());
            assert_eq!(fs::read(shared.join("0")).unwrap(), b"latest");
            fs::write(shared.join("0"), b"synced again").unwrap();
            assert_eq!(
                read(slot, Some(vec!["story".into()])).unwrap()[0].1,
                b"latest"
            );
        });
    }

    #[cfg(windows)]
    #[test]
    fn only_linked_version_is_listed_and_a_broken_link_cannot_be_overwritten() {
        with_slot(|slot| {
            let root = slot.dir.parent().unwrap();
            let shared = root.join("shared.save");
            let link = slot.dir.join("v6");
            fs::rename(&link, &shared).unwrap();
            junction(&link, &shared);
            assert_eq!(containers(root), [(slot.name.clone(), slot.dir.clone())]);
            assert_eq!(read(slot, None).unwrap()[0].1, b"old");
            fs::rename(&shared, root.join("offline.save")).unwrap();
            assert_eq!(update(slot), NO_ACCESS);
            assert!(link.is_symlink());
            assert!(!slot.dir.join("v7").exists());
        });
    }

    #[cfg(windows)]
    #[test]
    fn linked_saves_root_still_updates_local_versions_in_place() {
        with_slot(|slot| {
            let root = slot.dir.parent().unwrap();
            let saves = root.join("saves");
            let shared = root.join("shared.save");
            let provider = Provider::open(&shared, None).unwrap();
            let original = provider.container(&slot.name);
            fs::rename(&slot.dir, &original.dir).unwrap();
            junction(&saves, &shared);
            let via_link = Provider::open(&saves, None).unwrap().container(&slot.name);
            assert_eq!(read(&via_link, None).unwrap()[0].1, b"old");
            assert_eq!(update(&via_link), S_OK);
            assert!(saves.is_symlink());
            assert!(original.dir.join("v7/manifest").is_file());
            assert!(!original.dir.join("v6").exists());
            assert_eq!(
                read(&original, Some(vec!["story".into()])).unwrap()[0].1,
                b"old"
            );
        });
    }

    #[cfg(windows)]
    #[test]
    fn older_link_keeps_its_target_when_the_slot_is_updated() {
        with_slot(|slot| {
            let link = slot.dir.join("v5");
            junction(&link, &slot.dir.join("v6"));
            assert_eq!(update(slot), S_OK);
            assert_eq!(fs::read(link.join("0")).unwrap(), b"old");
            assert!(slot.dir.join("v7/manifest").is_file());
        });
    }

    #[cfg(windows)]
    #[test]
    fn linked_version_can_point_to_an_older_folder_in_the_same_slot() {
        with_slot(|slot| {
            let link = slot.dir.join("v7");
            junction(&link, &slot.dir.join("v6"));
            assert_eq!(current(&slot.dir).unwrap().unwrap().dir, link);
            assert_eq!(update(slot), S_OK);
            assert_eq!(read(slot, Some(vec!["story".into()])).unwrap()[0].1, b"old");
            assert_eq!(fs::read(link.join("0")).unwrap(), b"old");
        });
    }

    #[test]
    fn missing_blob_keeps_the_complete_version_and_next_write_skips_occupied_numbers() {
        with_slot(|slot| {
            let dir = &slot.dir;
            fs::create_dir(dir.join("v7")).unwrap();
            fs::write(
                dir.join("v7/manifest"),
                manifest(&slot.name, "partial", &["story", "extra"]),
            )
            .unwrap();
            fs::write(dir.join("v7/0"), b"partial").unwrap();
            assert_eq!(
                read(slot, None).unwrap(),
                [("story".into(), b"old".to_vec())]
            );
            assert!(dir.join("v7/0").exists());
            fs::write(dir.join("v8"), b"occupied").unwrap();
            fs::create_dir(dir.join("v9.new")).unwrap();
            assert_eq!(update(slot), S_OK);
            assert!(dir.join("v9/manifest").is_file());
            assert_eq!(
                read(slot, Some(vec!["story".into(), "extra".into()])).unwrap(),
                [
                    ("story".into(), b"old".to_vec()),
                    ("extra".into(), b"new".to_vec())
                ]
            );
            assert_eq!(fs::read(dir.join("v8")).unwrap(), b"occupied");
            assert_eq!(current(dir).unwrap().unwrap().display, "manual");
        });
    }

    #[test]
    fn broken_manifests_do_not_hide_a_slot_or_allow_an_empty_overwrite() {
        with_slot(|slot| {
            let dir = &slot.dir;
            fs::create_dir(dir.join("v7")).unwrap();
            fs::create_dir(dir.join("v8")).unwrap();
            fs::write(dir.join("v8/manifest"), [8, 0, 0, 0]).unwrap();
            assert_eq!(containers(dir.parent().unwrap()).len(), 1);
            assert_eq!(fs::read(dir.join("v6/0")).unwrap(), b"old");
            fs::remove_file(dir.join("v6/manifest")).unwrap();
            assert!(current(dir).is_err());
            assert_eq!(update(slot), NO_ACCESS);
            assert_eq!(fs::read(dir.join("v6/0")).unwrap(), b"old");
            assert!(dir.join("v8/manifest").exists());
        });
    }

    #[test]
    fn another_containers_manifest_cannot_prune_the_saved_slot() {
        with_slot(|slot| {
            let dir = &slot.dir;
            commit(
                dir,
                7,
                "SARC0015",
                "other",
                &[("story", Source::Data(b"wrong"))],
            )
            .unwrap();
            assert!(current(dir).is_err());
            assert_eq!(update(slot), NO_ACCESS);
            assert_eq!(fs::read(dir.join("v6/0")).unwrap(), b"old");
            assert!(dir.join("v7/0").exists());
        });
    }

    #[test]
    fn complete_newer_save_wins_and_exhausted_versions_do_not_wrap() {
        with_slot(|slot| {
            let dir = &slot.dir;
            commit(
                dir,
                10,
                &slot.name,
                "latest",
                &[("story", Source::Data(b"latest"))],
            )
            .unwrap();
            assert_eq!(read(slot, None).unwrap()[0].1, b"latest");
            assert!(!dir.join("v6").exists());
            fs::create_dir(dir.join(format!("v{}", u64::MAX))).unwrap();
            assert_eq!(update(slot), NO_ACCESS);
            assert_eq!(read(slot, None).unwrap()[0].1, b"latest");
            assert!(!dir.join("v0").exists());
        });
    }

    #[test]
    fn a_folder_made_by_hand_among_the_saves_is_left_alone() {
        with_slot(|slot| {
            let root = slot.dir.parent().unwrap();
            let backup = root.join("Backup");
            fs::create_dir_all(backup.join("SARC0001/v6")).unwrap();
            fs::write(backup.join("SARC0001/v6/0"), b"copy").unwrap();
            fs::write(backup.join("notes.txt"), b"mine").unwrap();
            fs::write(backup.join("notes"), b"mine").unwrap();
            assert_eq!(containers(root), [(slot.name.clone(), slot.dir.clone())]);
            assert_eq!(fs::read(backup.join("SARC0001/v6/0")).unwrap(), b"copy");
            assert!(backup.join("notes.txt").is_file() && backup.join("notes").is_file());

            // Nor a copied version, an empty folder, or one named like a save.
            for (folder, files) in [
                ("v6", &["0", "manifest"][..]),
                ("New", &[]),
                (slot.name.as_str(), &["story"]),
            ] {
                let own = root.join(folder);
                fs::create_dir(&own).unwrap();
                for file in files {
                    fs::write(own.join(file), b"mine").unwrap();
                }
                assert_eq!(containers(root), [(slot.name.clone(), slot.dir.clone())]);
                assert!(own.is_dir() && files.iter().all(|f| own.join(f).is_file()));
            }

            // A save of the old layout is still taken, with `.display` or without.
            for (name, display) in [("OLD0001", true), ("OLD0002", false)] {
                let old = root.join(name);
                fs::create_dir(&old).unwrap();
                fs::write(old.join("story"), b"old").unwrap();
                if display {
                    fs::write(old.join(".display"), b"Slot").unwrap();
                }
                assert!(containers(root).iter().any(|(n, _)| n == name));
                let moved = current(&container_dir(root, name)).unwrap().unwrap();
                assert_eq!(fs::read(moved.blob(0)).unwrap(), b"old");
                assert!(!old.exists());
            }
        });
    }

    #[cfg(windows)]
    #[test]
    fn leftovers_held_by_another_program_do_not_hide_the_save() {
        use std::os::windows::fs::OpenOptionsExt as _;
        with_slot(|slot| {
            let dir = &slot.dir;
            let story = [("story", Source::Data(b"latest"))];
            commit(dir, 7, &slot.name, "latest", &story).unwrap();
            fs::create_dir(dir.join("v5.new")).unwrap();
            fs::write(dir.join("v5.new/0"), b"partial").unwrap();
            let held = ["v6/0", "v5.new/0"].map(|file| {
                fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(dir.join(file))
                    .unwrap()
            });
            assert_eq!(containers(dir.parent().unwrap()).len(), 1);
            assert_eq!(read(slot, None).unwrap()[0].1, b"latest");
            assert_eq!(update(slot), S_OK);
            drop(held);
            assert_eq!(current(dir).unwrap().unwrap().dir, dir.join("v8"));
            assert!(!dir.join("v6").exists() && !dir.join("v5.new").exists());
        });
    }

    #[test]
    fn a_copied_save_folder_is_not_a_second_save() {
        with_slot(|slot| {
            let root = slot.dir.parent().unwrap();
            let folder = slot.dir.file_name().unwrap().to_str().unwrap();
            let copy = root.join(format!("{folder} - Copy"));
            fs::create_dir_all(copy.join("v6")).unwrap();
            for file in [MANIFEST, "0"] {
                let from = slot.dir.join("v6").join(file);
                fs::copy(from, copy.join("v6").join(file)).unwrap();
            }
            assert_eq!(containers(root), [(slot.name.clone(), slot.dir.clone())]);
            assert_eq!(used_bytes(root), 3);
            assert!(copy.join("v6/0").is_file());
        });
    }

    #[cfg(windows)]
    #[test]
    fn locked_manifest_stops_recovery_until_it_can_be_read() {
        use std::os::windows::fs::OpenOptionsExt as _;
        with_slot(|slot| {
            let dir = &slot.dir;
            commit(
                dir,
                7,
                &slot.name,
                "busy",
                &[("story", Source::Data(b"locked"))],
            )
            .unwrap();
            let lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(dir.join("v7/manifest"))
                .unwrap();
            assert!(current(dir).is_err());
            assert_eq!(update(slot), NO_ACCESS);
            assert!(dir.join("v6/0").exists());
            drop(lock);
            assert_eq!(read(slot, None).unwrap()[0].1, b"locked");
        });
    }
}

#[cfg(test)]
mod async_save_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    /// The save the title handed over before the card was lost is there afterwards.
    #[test]
    fn a_lost_card_ends_the_process_after_the_save_being_written() {
        const ROOT: &str = "JAXE_TEST_LOST_CARD";
        let slot = |root: &Path| Container {
            name: "slot".into(),
            dir: container_dir(root, "slot"),
            startup: StartupProfile::default(),
        };
        if let Some(root) = std::env::var_os(ROOT) {
            let Container { name, dir, startup } = slot(Path::new(&root));
            let update = Update {
                generation: 0,
                name,
                dir,
                startup,
                display: None,
                changes: vec![("blob".into(), Some(b"last".to_vec()))],
            };
            let turn = Turn::take();
            // What `submit_async` leaves to its worker, on a slow disk.
            std::thread::spawn(move || {
                turn.wait();
                std::thread::sleep(Duration::from_millis(300));
                write(&update);
                drop(turn);
            });
            crate::modules::d3d12x::host_gpu_failed("test");
        }
        let root = std::env::temp_dir().join(format!("jaxe-lost-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let test = "modules::xgamesave::async_save_tests::\
                    a_lost_card_ends_the_process_after_the_save_being_written";
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(ROOT, &root)
            .output()
            .unwrap();
        let blobs = read(&slot(&root), None);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            child.status.code(),
            Some(0x887A_0005_u32 as i32),
            "{child:?}"
        );
        assert_eq!(blobs, Ok(vec![("blob".to_string(), b"last".to_vec())]));
    }

    /// A save that never ends does not hold the process.
    #[test]
    fn a_stuck_save_is_waited_for_no_longer_than_asked() {
        let stuck = Turn::take();
        assert!(!written_within(Duration::from_millis(20)));
        drop(stuck);
        assert!(written_within(Duration::from_secs(60)));
    }

    #[test]
    fn updates_are_written_in_order_and_seen_by_what_follows() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut held: Vec<Turn> = (0..5).map(|_| Turn::take()).collect();
        drop(held.remove(2));
        let threads: Vec<_> = held
            .into_iter()
            .rev()
            .map(|turn| {
                let order = order.clone();
                std::thread::spawn(move || {
                    turn.wait();
                    std::thread::sleep(Duration::from_millis(5));
                    order.lock().unwrap().push(turn.0);
                })
            })
            .collect();
        written();
        let seen = order.lock().unwrap().clone();
        assert_eq!(
            seen.len(),
            4,
            "written() returned before every update finished"
        );
        assert!(seen.is_sorted());
        for t in threads {
            t.join().unwrap();
        }

        let root = std::env::temp_dir().join(format!("jaxe-save-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut queue = std::ptr::null();
        assert_eq!(xasync::XTaskQueueCreate(0, 0, &mut queue), S_OK);
        let mut blocks: Vec<Box<AsyncBlock>> = Vec::new();
        for value in [b"first".as_slice(), b"second"] {
            let update = give(Update {
                generation: 0,
                name: "slot".into(),
                dir: container_dir(&root, "slot"),
                startup: StartupProfile::default(),
                display: None,
                changes: vec![("blob".into(), Some(value.to_vec()))],
            });
            // SAFETY: plain data; all zero is an idle block.
            let mut block: Box<AsyncBlock> = Box::new(unsafe { std::mem::zeroed() });
            block.queue = queue;
            assert_eq!(
                submit_async(std::ptr::null_mut(), update, &mut *block),
                S_OK
            );
            take(update);
            blocks.push(block);
        }
        let container = Container {
            name: "slot".into(),
            dir: container_dir(&root, "slot"),
            startup: StartupProfile::default(),
        };
        let blobs = read(&container, None).unwrap();
        assert_eq!(blobs, [("blob".to_string(), b"second".to_vec())]);
        for block in &mut blocks {
            assert_eq!(xasync::XAsyncGetStatus(&mut **block, true), S_OK);
            assert_eq!(submit_result(std::ptr::null_mut(), &mut **block), S_OK);
        }
        xasync::XTaskQueueCloseHandle(queue);
        let _ = std::fs::remove_dir_all(&root);
    }
}
