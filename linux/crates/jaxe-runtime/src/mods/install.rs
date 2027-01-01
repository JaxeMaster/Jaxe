//! Installing a mod from a zip, removing it and going back to its previous copy, for the launcher's Mods page.
//!
//! A zip is untrusted: it is read here, never by a tool that would write where its names point, and is unpacked and
//! checked under `.jaxe/` before anything in the mods folder changes. Nothing in it is run.
//!
//! The copy an update or a removal takes out goes whole to `.jaxe/previous/<mod-id>/`, one per mod.
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use super::packages::{
    Directory, DiscoveredMod, Manifest, ModStatus, STATE_DIR, StateFile, discover, is_valid_mod_id, legacy_library,
    manifest_table_name, read_manifest, validate_package_library, windows_library,
};

const PREVIOUS: &str = "previous";
const MANIFEST: &str = "mod.toml";
/// More than any mod needs, and little enough that a zip made to fill the disk stops early.
const MOST_FILES: usize = 20_000;
const MOST_BYTES: u64 = 4 << 30;

type Result<T> = std::result::Result<T, String>;

/// What [`install_zip`] put in the mods folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The version it took the place of, empty if that did not say; `None` for a mod that was not there.
    pub replaced: Option<String>,
    /// Files of the older copy the zip does not have, such as the player's settings, that were kept.
    pub kept: usize,
}

/// The copy [`restore`] brings back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Previous {
    pub id: String,
    pub name: String,
    pub version: String,
}

fn failed(what: impl std::fmt::Display) -> impl Fn(io::Error) -> String {
    move |error| format!("{what}: {error}")
}

/// Installs the one mod the zip at `zip` holds, or updates it. A new mod starts switched off, whatever its `mod.toml`
/// says; an updated one keeps its switch and every file the zip does not bring.
pub fn install_zip(root: &Path, zip: &Path) -> Result<Installed> {
    let file = File::open(zip).map_err(failed(zip.display()))?;
    let mut archive = ZipArchive::new(file).map_err(|error| format!("this is not a zip file, or it is damaged ({error})"))?;
    let files = listed(&mut archive)?;
    let package = find_package(&files)?;

    fs::create_dir_all(root).map_err(failed(root.display()))?;
    let store = Store::lock(root)?;
    let root = &store.root.path();
    let work = store.work_folder()?;
    let staged = work.path().join("new");
    unpack(&mut archive, &files, &package, &staged)?;
    let (manifest, library) = check(&staged)?;

    let new = Identity::of(&staged);
    let id = choose_id(root, &store.previous, &package, &new, &library)?;
    let backup = store.backup(&id)?;
    let target = root.join(&id);
    let plan = discover(root);
    let current = plan.all.iter().find(|found| found.id == id);
    if current.is_some_and(|found| found.dir != target) || root.join(format!("{id}.so")).symlink_metadata().is_ok() {
        return Err(format!("{id}.so is already in the mods folder. Remove it first, then install the zip"));
    }
    let there = target.symlink_metadata().is_ok();
    if there && !target.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err(format!("{} is in the way", target.display()));
    }

    // A mod removed earlier gets its settings back too.
    let older = if there { Some(target.clone()) } else { backup.as_ref().map(Backup::path).filter(|path| path.is_dir()) };
    let kept = match &older {
        Some(older) => {
            let library = read_package(older).and_then(|(_, library)| library.file_name().map(PathBuf::from));
            carry(older, &staged, library.as_deref(), true).map_err(failed("the mod's own files could not be kept"))?
        }
        None => 0,
    };

    let installed = Installed {
        name: manifest.name.clone().filter(|name| !name.trim().is_empty()).unwrap_or_else(|| id.clone()),
        version: manifest.version.clone(),
        // What is there may be no working mod, such as one made for Windows.
        replaced: current.filter(|found| found.library.is_some()).map(|found| found.version.clone()),
        kept,
        id: id.clone(),
    };
    // Before the files are in place, and always written down, so a mod that asks to start on never does by itself.
    // Only the same mod takes over the switch: what is in the folder may not say what it is.
    let enabled = current.is_some_and(|found| found.enabled && new.same_as(&Identity::of(&target)) == Some(true));
    switch(&store.state, &id, enabled)?;
    if there && fs::read_dir(&target).is_ok_and(|mut entries| entries.next().is_none()) {
        fs::remove_dir(&target).map_err(failed(target.display()))?;
    } else if there {
        store.set_aside(&id, &target, work.path())?;
    }
    if let Err(error) = fs::rename(&staged, &target) {
        if there {
            store.put_back(&id, &target, work.path());
        }
        return Err(failed(target.display())(error));
    }
    Ok(installed)
}

/// Takes the mod out of the folder and switches it off. [`restore`] brings it back.
pub fn remove(root: &Path, id: &str) -> Result<()> {
    let store = Store::lock(root)?;
    let root = &store.root.path();
    let _ = store.backup(id)?;
    let place = place(root, id)?.ok_or("it is no longer in the mods folder")?;
    let work = store.work_folder()?;
    // First, so that a switch that can't be saved leaves the mod and its previous copy where they are.
    let before = store.state.load();
    switch(&store.state, id, false)?;
    store.set_aside(id, &place, work.path()).inspect_err(|_| {
        let _ = before.save(&store.state);
    })
}

/// Puts the previous copy of a mod back. A copy in the folder now becomes the previous one, so doing it again undoes it.
pub fn restore(root: &Path, id: &str) -> Result<()> {
    let store = Store::lock(root)?;
    let root = &store.root.path();
    // A folder with only a mod's settings is no mod, but is swapped like one.
    let folder = || Some(root.join(id)).filter(|folder| holds_something(folder));
    let place = place(root, id)?.or_else(folder);
    let backup = store.backup(id)?.ok_or("there is no previous copy")?;
    let old = backup.path();
    let work = store.work_folder()?;
    let taken = work.path().join("restored");
    fs::rename(&old, &taken).map_err(failed(old.display()))?;
    if let Some(place) = &place
        && let Err(error) = store.set_aside(id, place, work.path())
    {
        let _ = fs::rename(&taken, &old);
        return Err(error);
    }
    let target = root.join(&backup.name);
    if let Err(error) = fs::rename(&taken, &target) {
        if let Some(place) = &place {
            store.put_back(id, place, work.path());
        }
        let _ = fs::rename(&taken, &old);
        return Err(failed(target.display())(error));
    }
    let _ = fs::remove_dir(store.previous.path().join(id));
    // What the other copy did at the last start is not this one's: `last_failure` goes by when the file changed.
    let library = if target.is_dir() { read_package(&target).map(|(_, library)| library) } else { Some(target) };
    if let Some(library) = library
        && let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(library)
        && let Ok(meta) = file.metadata()
        && meta.is_file()
    {
        let _ = file.set_permissions(meta.permissions());
    }
    Ok(())
}

/// Deletes the previous copy of a mod for good.
pub fn forget_previous(root: &Path, id: &str) -> Result<()> {
    let store = Store::lock(root)?;
    store.backup(id)?.ok_or("there is no previous copy")?;
    let folder = store.previous.path().join(id);
    fs::remove_dir_all(&folder).map_err(failed("deleting the previous copy"))
}

/// The copies that can be restored, by mod id. Listing must never create a folder.
pub fn previous(root: &Path) -> Vec<Previous> {
    let Ok(root) = Directory::open(root) else { return Vec::new() };
    let Ok(state) = Directory::open(&root.path().join(STATE_DIR)) else { return Vec::new() };
    let Ok(previous) = Directory::open(&state.path().join(PREVIOUS)) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(previous.path()) else { return Vec::new() };
    let mut found: Vec<Previous> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.to_owned();
            let backup = Backup::open(&previous, &id).ok()??;
            let old = backup.path();
            let manifest = read_manifest(&old.join(MANIFEST)).ok().and_then(|raw| Manifest::for_install(&raw).ok());
            let manifest = manifest.unwrap_or_default();
            let name = manifest.name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| id.clone());
            Some(Previous { id, name, version: manifest.version })
        })
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

struct Entry {
    index: usize,
    path: PathBuf,
    mode: u32,
}

/// The files of the zip, refusing one whose names or sizes no mod has.
fn listed(archive: &mut ZipArchive<File>) -> Result<Vec<Entry>> {
    if archive.len() > MOST_FILES {
        return Err(format!("it holds more than {MOST_FILES} files"));
    }
    let mut files = Vec::new();
    let mut bytes = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(damaged)?;
        // Some Windows tools write their own separator.
        let name = entry.name().map_err(damaged)?.replace('\\', "/");
        let mode = entry.unix_mode().unwrap_or(0o644);
        if name.ends_with('/') || entry.is_dir() || mode & libc::S_IFMT == libc::S_IFDIR {
            continue;
        }
        let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
        if name.starts_with('/') || name.contains('\0') || parts.is_empty() || parts.contains(&"..") {
            return Err(format!("it holds a file outside its own folder ({name:?})"));
        }
        if !matches!(mode & libc::S_IFMT, 0 | libc::S_IFREG) {
            return Err(format!("it holds a link or a device ({name:?}); a mod's zip may only hold files"));
        }
        if entry.encrypted() {
            return Err("it is locked with a password. Unpack it and make a zip without one".to_owned());
        }
        bytes = bytes.saturating_add(entry.size());
        if bytes > MOST_BYTES {
            return Err(too_big());
        }
        if parts[0] != "__MACOSX" {
            files.push(Entry { index, path: parts.iter().collect(), mode });
        }
    }
    Ok(files)
}

fn damaged(error: zip::result::ZipError) -> String {
    format!("this zip is damaged: {error}")
}

fn too_big() -> String {
    format!("it unpacks to more than {} GB", MOST_BYTES >> 30)
}

/// Where in the zip its one mod is, empty for the top: beside the topmost `mod.toml`, else beside the topmost `.so`.
/// Another `mod.toml` or `.so` inside that folder is part of the mod; one beside the folder is another mod.
fn find_package(files: &[Entry]) -> Result<PathBuf> {
    let manifest = |path: &Path| path.file_name().is_some_and(|name| name == MANIFEST);
    let library = |path: &Path| path.extension().is_some_and(|ext| ext == "so");
    let folders = |wanted: &dyn Fn(&Path) -> bool| -> BTreeSet<&Path> {
        files.iter().filter(|file| wanted(&file.path)).filter_map(|file| file.path.parent()).collect()
    };
    let topmost = |found: BTreeSet<&Path>| found.into_iter().min_by_key(|folder| folder.components().count()).map(Path::to_owned);
    let has = |extension: &str| files.iter().any(|file| file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension)));
    let found = topmost(folders(&manifest)).or_else(|| topmost(folders(&library)));
    match found {
        Some(found) if folders(&|path| manifest(path) || library(path)).iter().any(|folder| !folder.starts_with(&found)) => {
            Err("it holds more than one mod. Install them one zip at a time".to_owned())
        }
        Some(found) => Ok(found),
        None if has("asi") || has("dll") => {
            Err("this mod is made for Windows. Jaxe on Linux needs the mod's Linux version (.so)".to_owned())
        }
        None if has("luau") || has("lua") => {
            Err("this is a script for VISE. Put it in the VISE scripts folder instead".to_owned())
        }
        None => Err("there is no Linux mod (.so) in it".to_owned()),
    }
}

fn unpack(archive: &mut ZipArchive<File>, files: &[Entry], folder: &Path, to: &Path) -> Result<()> {
    fs::create_dir(to).map_err(failed(to.display()))?;
    let mut left = MOST_BYTES;
    for file in files {
        let Ok(relative) = file.path.strip_prefix(folder) else { continue };
        let name = relative.display();
        let path = to.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(failed(&name))?;
        }
        // Helper programs stay programs; no other mode bit is taken over.
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644 | (file.mode & 0o111))
            .open(&path)
            .map_err(failed(&name))?;
        let entry = archive.by_index(file.index).map_err(|error| format!("{name}: {error}"))?;
        // The sizes a zip states need not be true.
        let written = io::copy(&mut entry.take(left + 1), &mut out).map_err(failed(&name))?;
        left = left.checked_sub(written).ok_or_else(too_big)?;
    }
    Ok(())
}

/// The manifest and library of the package folder `dir`, as far as they can be read.
fn read_package(dir: &Path) -> Option<(Manifest, PathBuf)> {
    match read_manifest(&dir.join(MANIFEST)) {
        Ok(raw) => {
            let manifest = Manifest::for_install(&raw).ok()?;
            let library = validate_package_library(dir, &manifest.library).ok()?;
            Some((manifest, library))
        }
        Err(_) => Some((Manifest::default(), legacy_library(dir)?)),
    }
}

/// Checks the unpacked mod as a start of the title would, without loading it.
fn check(dir: &Path) -> Result<(Manifest, PathBuf)> {
    let (manifest, library) = match read_manifest(&dir.join(MANIFEST)) {
        Ok(raw) => {
            let manifest = Manifest::for_install(&raw)?;
            let library = validate_package_library(dir, &manifest.library)
                .map_err(|why| format!("{why}. If this is the mod's source, look for its ready-built zip"))?;
            (manifest, library)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            (Manifest::default(), legacy_library(dir).ok_or("there is no Linux mod (.so) in it")?)
        }
        Err(error) => return Err(failed(MANIFEST)(error)),
    };
    let mut magic = [0; 4];
    let elf = File::open(&library).and_then(|mut file| file.read_exact(&mut magic)).is_ok() && magic == *b"\x7fELF";
    if !elf {
        return Err(format!("{} is not a Linux library", library.file_name().unwrap_or_default().display()));
    }
    match super::exports::unusable(&library) {
        Some(why) => Err(format!("{} {why}", library.file_name().unwrap_or_default().display())),
        None => Ok((manifest, library)),
    }
}

/// What tells one mod from another: the `name` in its `mod.toml` and its library.
#[derive(Debug, Default)]
struct Identity {
    name: Option<String>,
    library: Option<String>,
}

impl Identity {
    /// Of the package folder or loose library at `path`, even if it can't run.
    fn of(path: &Path) -> Self {
        let library = |path: &Path| Some(library_name(path)).filter(|name| !name.is_empty());
        if !path.is_dir() {
            return Self { name: None, library: library(path) };
        }
        match read_manifest(&path.join(MANIFEST)) {
            Ok(raw) => {
                let table = toml::from_str::<toml::Table>(&raw).unwrap_or_default();
                let named = table.get("library").and_then(|name| name.as_str()).map(Path::new);
                Self { name: manifest_table_name(&table), library: named.and_then(library) }
            }
            Err(_) => Self { name: None, library: legacy_library(path).as_deref().and_then(library) },
        }
    }

    /// `None` if one of them does not say, such as a folder with only settings or the Windows build.
    fn same_as(&self, other: &Self) -> Option<bool> {
        let same = |a: &Option<String>, b: &Option<String>| Some(a.as_ref()?.trim().eq_ignore_ascii_case(b.as_ref()?.trim()));
        same(&self.name, &other.name).or_else(|| same(&self.library, &other.library))
    }
}

/// "liblamp_mod.so" is "lamp-mod".
fn library_name(library: &Path) -> String {
    let stem = library.file_stem().and_then(|name| name.to_str()).unwrap_or_default();
    stem.strip_prefix("lib").filter(|rest| !rest.is_empty()).unwrap_or(stem).replace('_', "-")
}

/// The folder the mod goes to. A mod that is already there under another folder name is updated where it is, since many
/// zips name their folder after the version. Others name it "release", so a folder that another mod has, or had before
/// it was removed, is never taken: the mod is then named after its library.
fn choose_id(root: &Path, previous: &Directory, package: &Path, new: &Identity, library: &Path) -> Result<String> {
    let folder = package.file_name().and_then(|name| name.to_str()).filter(|id| is_valid_mod_id(id));
    let plan = discover(root);
    let there: Vec<(&DiscoveredMod, Identity)> = plan.all.iter().map(|found| {
        let path = if found.dir == root { found.library.clone().unwrap_or_else(|| root.join(&found.id)) } else { found.dir.clone() };
        let identity = if path.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
            Identity::default()
        } else {
            Identity::of(&path)
        };
        (found, identity)
    }).collect();
    if let Some(id) = folder && there.iter().any(|(found, old)| found.id == id && new.same_as(old) == Some(true)) {
        return Ok(id.to_owned());
    }
    if new.name.is_some() {
        let mut same = there.iter().filter(|(found, old)| found.dir != root && old.name == new.name && old.library == new.library);
        if let (Some((found, _)), None) = (same.next(), same.next()) {
            return Ok(found.id.clone());
        }
    }
    let named = library_name(library);
    let mut taken = None;
    for id in folder.into_iter().chain([named.as_str()]) {
        if !is_valid_mod_id(id) {
            return Err(format!("invalid mod id '{id}'"));
        }
        let before = Backup::open(previous, id)?.map(|old| Identity::of(&old.path()));
        let mut others = there.iter().filter(|(found, _)| found.id == id).map(|(_, old)| old).chain(&before);
        if !others.any(|old| new.same_as(old) == Some(false)) {
            return Ok(id.to_owned());
        }
        taken = Some(id);
    }
    let id = taken.unwrap_or_default();
    Err(format!("another mod has the folder name {id}. Remove that mod and delete its previous copy first"))
}

/// Copies what `from` has and `to` lacks into `to`, but not the mod itself: at the top its manifest, its `library`
/// and what was made for Windows stay behind. Returns how many files it copied.
fn carry(from: &Path, to: &Path, library: Option<&Path>, top: bool) -> io::Result<usize> {
    let mut kept = 0;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (name, path) = (entry.file_name(), entry.path());
        let kind = entry.file_type()?;
        if top && kind.is_file() && (name == MANIFEST || library == Some(Path::new(&name)) || windows_library(&path)) {
            continue;
        }
        let new = to.join(&name);
        let there = new.symlink_metadata().ok();
        if kind.is_dir() {
            if there.as_ref().is_none_or(fs::Metadata::is_dir) {
                if there.is_none() {
                    fs::create_dir(&new)?;
                }
                kept += carry(&path, &new, None, false)?;
            }
        } else if there.is_none() && kind.is_file() {
            fs::copy(&path, &new)?;
            kept += 1;
        } else if there.is_none() && kind.is_symlink() {
            symlink(fs::read_link(&path)?, &new)?;
            kept += 1;
        }
    }
    Ok(kept)
}

/// Where the mod `id` lies in the mods folder: its package folder, or its loose library.
fn place(root: &Path, id: &str) -> Result<Option<PathBuf>> {
    if !is_valid_mod_id(id) {
        return Err(format!("invalid mod id '{id}'"));
    }
    let mut found = discover(root).all.into_iter().filter(|found| found.id == id);
    let Some(found) = found.next() else { return Ok(None) };
    if matches!(&found.status, ModStatus::Failed(why) if why.starts_with("duplicate mod id")) {
        return Err(format!("{id} is in the mods folder twice, as a folder and as a file. Delete one of them first"));
    }
    if found.dir != root && found.dir.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        return Err(format!("cannot move a linked mod: {id}"));
    }
    if found.dir != root {
        return Ok(Some(found.dir));
    }
    Ok(Some(found.library.unwrap_or_else(|| root.join(format!("{id}.so")))))
}

/// The lock, work directory and backup operations must refer to the same state directory.
struct Store {
    root: Directory,
    state: Directory,
    previous: Directory,
}

impl Store {
    fn lock(root: &Path) -> Result<Self> {
        let root = Directory::open(root).map_err(failed(root.display()))?;
        let state = StateFile::lock(&root).map_err(|error| format!("{error:#}"))?;
        let previous = Directory::ensure(&state.path().join(PREVIOUS)).map_err(failed("opening previous copies"))?;
        Ok(Self { root, state, previous })
    }

    fn work_folder(&self) -> Result<tempfile::TempDir> {
        tempfile::Builder::new().prefix("install-").tempdir_in(self.state.path()).map_err(failed("staging a mod"))
    }

    fn backup(&self, id: &str) -> Result<Option<Backup>> {
        Backup::open(&self.previous, id)
    }
}

/// A backup contains exactly one package named after the id, or its loose library.
struct Backup {
    slot: Directory,
    name: std::ffi::OsString,
}

impl Backup {
    fn open(previous: &Directory, id: &str) -> Result<Option<Self>> {
        if !is_valid_mod_id(id) {
            return Err(format!("invalid mod id '{id}'"));
        }
        let slot = match Directory::open(&previous.path().join(id)) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failed("opening the previous copy")(e)),
        };
        let mut entries = fs::read_dir(slot.path()).map_err(failed(id))?;
        let Some(entry) = entries.next().transpose().map_err(failed(id))? else { return Ok(None) };
        let name = entry.file_name();
        let kind = entry.file_type().map_err(failed(id))?;
        let package = name == id && (kind.is_dir() || (kind.is_file() && windows_library(Path::new(&name))));
        let loose = name == std::ffi::OsStr::new(&format!("{id}.so")) && kind.is_file();
        if !(package || loose) || entries.next().is_some() {
            return Err(format!("invalid previous copy of {id}"));
        }
        Ok(Some(Self { slot, name }))
    }

    fn path(&self) -> PathBuf {
        self.slot.path().join(&self.name)
    }
}

fn holds_something(folder: &Path) -> bool {
    folder.symlink_metadata().is_ok_and(|meta| meta.is_dir())
        && fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some())
}

impl Store {
    /// Undo a rotation, including the backup from before it.
    fn put_back(&self, id: &str, place: &Path, work: &Path) {
        let folder = self.previous.path().join(id);
        if let Ok(Some(old)) = self.backup(id)
            && fs::rename(old.path(), place).is_ok()
            && fs::remove_dir(&folder).is_ok()
        {
            let _ = fs::rename(work.join("older"), &folder);
        }
    }

    /// The caller has already checked the old slot before changing the switch.
    fn set_aside(&self, id: &str, place: &Path, work: &Path) -> Result<()> {
        let name = place.file_name().ok_or("invalid mod folder")?;
        let folder = self.previous.path().join(id);
        let older = work.join("older");
        let had = match fs::rename(&folder, &older) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(failed(id)(e)),
        };
        let moved = fs::create_dir(&folder)
            .and_then(|()| Directory::open(&folder))
            .and_then(|slot| fs::rename(place, slot.path().join(name)));
        moved.map_err(|error| {
            let _ = fs::remove_dir(&folder);
            if had {
                let _ = fs::rename(&older, &folder);
            }
            failed(id)(error)
        })
    }
}

/// Change a switch under the same directory lock as the install.
fn switch(dir: &Directory, id: &str, on: bool) -> Result<()> {
    let mut state = dir.load();
    state.enabled.insert(id.to_owned(), on);
    state.save(dir).map_err(|error| format!("{error:#}"))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::sync::LazyLock;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use crate::mods::{HostServices, InitEnv, input, save_enabled_override, switched_on};

    use super::*;

    const ENTRY: &str = "_Bool jaxe_mod_entry(const void *host, void *callbacks) { return 1; }";

    fn built(code: &str) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let (source, library) = (dir.path().join("mod.c"), dir.path().join("mod.so"));
        fs::write(&source, code).unwrap();
        let cc = Command::new("cc").args(["-shared", "-fPIC", "-o"]).args([&library, &source]).status();
        assert!(cc.expect("invoke cc").success(), "{code}");
        fs::read(library).unwrap()
    }

    /// A mod that loads and does nothing.
    fn library() -> &'static [u8] {
        static BUILT: LazyLock<Vec<u8>> = LazyLock::new(|| built(ENTRY));
        &BUILT
    }

    fn about(version: &str) -> String {
        format!("name = 'Lights'\nversion = '{version}'\nlibrary = 'liblights.so'\nenabled = true\n")
    }

    fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default().unix_permissions(0o644)).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    struct Folder {
        dir: tempfile::TempDir,
    }

    impl Folder {
        fn new() -> Self {
            Self { dir: tempfile::tempdir().unwrap() }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("mods")
        }

        fn install_bytes(&self, zip: &[u8]) -> Result<Installed> {
            let path = self.dir.path().join("mod.zip");
            fs::write(&path, zip).unwrap();
            install_zip(&self.root(), &path)
        }

        fn install(&self, files: &[(&str, &[u8])]) -> Result<Installed> {
            self.install_bytes(&zipped(files))
        }

        fn lights(&self, folder: &str, version: &str) -> Result<Installed> {
            self.install(&[
                (&format!("{folder}liblights.so"), library()),
                (&format!("{folder}mod.toml"), about(version).as_bytes()),
                (&format!("{folder}data/lamps.txt"), version.as_bytes()),
            ])
        }

        fn read(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.root().join(file)).ok()
        }

        /// The files outside `.jaxe/`, and what is left there of a half-done install.
        fn all(&self) -> Vec<String> {
            let all = walk(&self.root());
            all.into_iter().filter(|file| !file.starts_with(".jaxe/") || file.contains("install-")).collect()
        }

        fn version(&self) -> Option<String> {
            discover(&self.root()).all.first().map(|found| found.version.clone())
        }
    }

    fn walk(root: &Path) -> Vec<String> {
        let mut files = Vec::new();
        let mut folders = vec![root.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.file_type().unwrap().is_dir() {
                    folders.push(entry.path());
                } else {
                    files.push(entry.path().strip_prefix(root).unwrap().to_str().unwrap().to_owned());
                }
            }
        }
        files.sort();
        files
    }

    #[test]
    fn a_new_mod_is_put_in_its_folder_and_stays_off_even_if_it_asks_to_be_on() {
        for (folder, id) in [("lights/", "lights"), ("", "lights"), ("pack/lamp-mod/", "lamp-mod")] {
            let mods = Folder::new();
            let done = mods.lights(folder, "1.0").unwrap();
            assert_eq!((done.id.as_str(), done.name.as_str(), done.replaced, done.kept), (id, "Lights", None, 0));
            assert_eq!(mods.all(), ["data/lamps.txt", "liblights.so", "mod.toml"].map(|file| format!("{id}/{file}")));
            let plan = discover(&mods.root());
            assert_eq!((plan.all[0].status.clone(), plan.load_order.len()), (ModStatus::Disabled, 0));
        }
    }

    #[test]
    fn an_update_keeps_the_switch_and_the_players_files_and_restore_goes_back_and_forth() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        save_enabled_override(&root, "lights", true).unwrap();
        fs::write(root.join("lights/data/settings.ini"), "bright").unwrap();
        fs::write(root.join("lights/data/lamps.txt"), "edited").unwrap();

        // Zips often name their folder after the version.
        let done = mods.lights("Lights-2.0/", "2.0").unwrap();
        assert_eq!((done.id.as_str(), done.replaced.as_deref(), done.kept), ("lights", Some("1.0"), 1));
        assert!(switched_on(&root, "lights"));
        assert_eq!(mods.read("lights/data/settings.ini").as_deref(), Some("bright"));
        assert_eq!(mods.read("lights/data/lamps.txt").as_deref(), Some("2.0"));
        let old = Previous { id: "lights".into(), name: "Lights".into(), version: "1.0".into() };
        assert_eq!(previous(&root), [old]);

        restore(&root, "lights").unwrap();
        assert_eq!(mods.version().as_deref(), Some("1.0"));
        assert_eq!(mods.read("lights/data/lamps.txt").as_deref(), Some("edited"));
        assert_eq!(previous(&root)[0].version, "2.0");
        assert!(switched_on(&root, "lights"));
        restore(&root, "lights").unwrap();
        assert_eq!(mods.version().as_deref(), Some("2.0"));
        assert_eq!(mods.all().len(), 4, "{:?}", mods.all());
    }

    #[test]
    fn a_removed_mod_is_off_and_comes_back_by_restore_or_with_its_settings_by_a_new_install() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        save_enabled_override(&root, "lights", true).unwrap();
        fs::write(root.join("lights/settings.ini"), "bright").unwrap();

        remove(&root, "lights").unwrap();
        assert_eq!(mods.all(), Vec::<String>::new());
        assert!(!switched_on(&root, "lights"));
        assert!(remove(&root, "lights").is_err());
        restore(&root, "lights").unwrap();
        assert_eq!(mods.read("lights/settings.ini").as_deref(), Some("bright"));
        assert_eq!(previous(&root), []);

        remove(&root, "lights").unwrap();
        let done = mods.lights("lights/", "2.0").unwrap();
        assert_eq!((done.replaced, done.kept), (None, 1));
        assert_eq!(mods.read("lights/settings.ini").as_deref(), Some("bright"));
        forget_previous(&root, "lights").unwrap();
        assert_eq!(previous(&root), []);
        assert!(restore(&root, "lights").is_err());
        assert!(forget_previous(&root, "../..").is_err());
        assert_eq!(mods.version().as_deref(), Some("2.0"));
    }

    #[test]
    fn a_loose_library_is_removed_and_restored_and_never_doubled_by_a_zip() {
        let mods = Folder::new();
        let root = mods.root();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("lights.so"), library()).unwrap();
        assert!(mods.lights("lights/", "1.0").unwrap_err().contains("already in the mods folder"));
        remove(&root, "lights").unwrap();
        assert_eq!(mods.all(), Vec::<String>::new());
        restore(&root, "lights").unwrap();
        assert_eq!(mods.all(), ["lights.so"]);
    }

    #[test]
    fn a_folder_that_holds_only_the_windows_mod_is_replaced_by_the_linux_one() {
        let mods = Folder::new();
        let folder = mods.root().join("lights");
        fs::create_dir_all(folder.join("data")).unwrap();
        fs::write(folder.join("Lights.asi"), "MZ").unwrap();
        fs::write(folder.join("data/settings.ini"), "bright").unwrap();
        let done = mods.lights("lights/", "1.0").unwrap();
        assert_eq!((done.replaced, done.kept), (None, 1));
        assert!(mods.read("lights/Lights.asi").is_none());
        assert_eq!(discover(&mods.root()).all[0].status, ModStatus::Disabled);
        assert_eq!(previous(&mods.root()).len(), 1);
    }

    #[test]
    fn a_zip_that_is_no_safe_linux_mod_changes_nothing() {
        let toml = about("9.0");
        let toml = toml.as_bytes();
        let newer = format!("library = 'liblights.so'\nabi = '{}.0'", jaxe_mod::ABI_VERSION + 1);
        let link = {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            zip.start_file("lights/liblights.so", SimpleFileOptions::default()).unwrap();
            zip.write_all(library()).unwrap();
            zip.add_symlink("lights/data", "/etc", SimpleFileOptions::default()).unwrap();
            zip.finish().unwrap().into_inner()
        };
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"not a zip".to_vec(), "this is not a zip file"),
            (link, "a link"),
            (zipped(&[("lights/liblights.so", library()), ("lights/../../evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("lights/liblights.so", library()), ("/tmp/evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("lights/liblights.so", library()), ("lights\\..\\..\\evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("Lights.asi", b"MZ"), ("readme.txt", b"")]), "made for Windows"),
            (zipped(&[("lights.luau", b"")]), "VISE scripts folder"),
            (zipped(&[("readme.txt", b"")]), "no Linux mod"),
            (zipped(&[("lights/mod.toml", toml), ("lights/src/lib.rs", b"")]), "ready-built"),
            (zipped(&[("lights/mod.toml", toml), ("lights/liblights.so", b"MZ of Windows")]), "not a Linux library"),
            (zipped(&[("lights/mod.toml", newer.as_bytes()), ("lights/liblights.so", library())]), "newer Jaxe"),
            (zipped(&[("a/mod.toml", toml), ("a/liblights.so", library()), ("b/mod.toml", toml)]), "more than one mod"),
        ];
        let mods = Folder::new();
        mods.lights("lights/", "1.0").unwrap();
        let before = walk(mods.dir.path());
        for (zip, why) in cases {
            let error = mods.install_bytes(&zip).unwrap_err();
            assert!(error.contains(why), "{error:?} should say {why:?}");
            assert_eq!(walk(mods.dir.path()), before, "{why}");
            assert_eq!(mods.version().as_deref(), Some("1.0"));
        }
    }

    fn fog(folder: &str) -> Vec<(String, Vec<u8>)> {
        let toml = "name = 'Fog'\nversion = '3.0'\nlibrary = 'libfog.so'\n";
        vec![(format!("{folder}libfog.so"), library().to_vec()), (format!("{folder}mod.toml"), toml.into())]
    }

    fn install_all(mods: &Folder, files: &[(String, Vec<u8>)]) -> Result<Installed> {
        let files: Vec<(&str, &[u8])> = files.iter().map(|(name, bytes)| (name.as_str(), bytes.as_slice())).collect();
        mods.install(&files)
    }

    /// Each file in the mods folder and what it holds, `.jaxe/` with it.
    fn contents(mods: &Folder) -> Vec<(String, Vec<u8>)> {
        let root = mods.root();
        walk(&root).into_iter().map(|file| (file.clone(), fs::read(root.join(file)).unwrap())).collect()
    }

    #[test]
    fn another_mod_from_a_folder_of_the_same_name_is_put_beside_the_first_and_stays_off() {
        let mods = Folder::new();
        let root = mods.root();
        assert_eq!(mods.lights("release/", "1.0").unwrap().id, "release");
        save_enabled_override(&root, "release", true).unwrap();
        fs::write(root.join("release/settings.ini"), "bright").unwrap();

        let done = install_all(&mods, &fog("release/")).unwrap();
        assert_eq!((done.id.as_str(), done.replaced, done.kept), ("fog", None, 0));
        let plan = discover(&root);
        let on: Vec<_> = plan.all.iter().map(|found| (found.id.as_str(), found.name(), found.enabled)).collect();
        assert_eq!(on, [("fog", "Fog", false), ("release", "Lights", true)]);
        assert_eq!(plan.load_order.iter().map(|&at| plan.all[at].id.as_str()).collect::<Vec<_>>(), ["release"]);
        assert_eq!(previous(&root), []);

        // Each is still updated where it is, with its own switch.
        assert_eq!(install_all(&mods, &fog("release/")).unwrap().id, "fog");
        let done = mods.lights("release/", "2.0").unwrap();
        assert_eq!((done.id.as_str(), done.replaced.as_deref(), done.kept), ("release", Some("1.0"), 1));
        assert!(switched_on(&root, "release") && !switched_on(&root, "fog"));
    }

    #[test]
    fn another_mod_never_gets_the_settings_or_the_previous_copy_of_a_removed_one() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("release/", "1.0").unwrap();
        fs::write(root.join("release/settings.ini"), "bright").unwrap();
        remove(&root, "release").unwrap();
        let done = install_all(&mods, &fog("release/")).unwrap();
        assert_eq!((done.id.as_str(), done.kept), ("fog", 0));
        restore(&root, "release").unwrap();
        assert_eq!(mods.read("release/settings.ini").as_deref(), Some("bright"));
        assert_eq!(discover(&root).all.len(), 2);
    }

    #[test]
    fn a_mod_with_no_free_folder_name_is_refused_and_changes_nothing() {
        let mods = Folder::new();
        mods.lights("fog/", "1.0").unwrap();
        save_enabled_override(&mods.root(), "fog", true).unwrap();
        let before = contents(&mods);
        for folder in ["fog/", ""] {
            assert!(install_all(&mods, &fog(folder)).unwrap_err().contains("another mod has the folder name fog"));
            assert_eq!(contents(&mods), before);
        }
    }

    #[test]
    fn a_folder_that_does_not_say_what_it_was_gives_no_switch() {
        let mods = Folder::new();
        fs::create_dir_all(mods.root().join("lights")).unwrap();
        fs::write(mods.root().join("lights/Lights.asi"), "MZ").unwrap();
        save_enabled_override(&mods.root(), "lights", true).unwrap();
        mods.lights("lights/", "1.0").unwrap();
        assert!(!switched_on(&mods.root(), "lights"));
    }

    #[test]
    fn a_zip_with_two_mods_at_any_depth_changes_nothing_and_one_nested_mod_is_installed() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        mods.lights("lights/", "1.1").unwrap();
        save_enabled_override(&root, "lights", true).unwrap();
        let before = contents(&mods);
        let lights = |folder: &str| {
            vec![(format!("{folder}liblights.so"), library().to_vec()), (format!("{folder}mod.toml"), about("2.0").into_bytes())]
        };
        let loose = vec![("extra/fog/libfog.so".to_owned(), library().to_vec())];
        for (one, other) in [
            (lights("lights/"), fog("extra/fog/")),
            (lights("extra/more/lights/"), fog("fog/")),
            (lights("lights/"), loose.clone()),
            (vec![("lights/lights.so".to_owned(), library().to_vec())], loose),
        ] {
            let error = install_all(&mods, &[one, other].concat()).unwrap_err();
            assert!(error.contains("more than one mod"), "{error}");
            assert_eq!(contents(&mods), before);
        }

        // What lies inside the mod's own folder is part of it.
        let nested = [lights("pack/deep/lights/"), fog("pack/deep/lights/examples/fog/")].concat();
        assert_eq!(install_all(&mods, &nested).unwrap().id, "lights");
        assert_eq!(mods.version().as_deref(), Some("2.0"));
        assert!(mods.read("lights/examples/fog/mod.toml").is_some() && switched_on(&root, "lights"));
    }

    #[test]
    fn restore_swaps_a_folder_that_held_only_settings_both_ways() {
        let mods = Folder::new();
        let root = mods.root();
        fs::create_dir_all(root.join("lights")).unwrap();
        fs::write(root.join("lights/settings.ini"), "bright").unwrap();
        assert_eq!(mods.lights("lights/", "1.0").unwrap().kept, 1);
        let installed = mods.all();
        for _ in 0..2 {
            restore(&root, "lights").unwrap();
            assert_eq!(mods.all(), ["lights/settings.ini"]);
            assert_eq!(mods.read("lights/settings.ini").as_deref(), Some("bright"));
            assert_eq!(previous(&root)[0].version, "1.0");
            restore(&root, "lights").unwrap();
            assert_eq!(mods.all(), installed);
            assert_eq!(mods.read("lights/settings.ini").as_deref(), Some("bright"));
            assert_eq!(mods.version().as_deref(), Some("1.0"));
        }
    }

    #[test]
    fn a_switch_that_cannot_be_saved_leaves_the_mod_and_its_previous_copy() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        mods.lights("lights/", "2.0").unwrap();
        let state = root.join(".jaxe/state.toml");
        fs::remove_file(&state).unwrap();
        fs::create_dir(&state).unwrap();
        let before = contents(&mods);
        assert!(remove(&root, "lights").is_err());
        assert_eq!(contents(&mods), before);
        assert!(mods.lights("lights/", "3.0").is_err());
        assert_eq!(contents(&mods), before);
        assert_eq!((mods.version().as_deref(), previous(&root)[0].version.as_str()), (Some("2.0"), "1.0"));

        fs::remove_dir(&state).unwrap();
        remove(&root, "lights").unwrap();
        assert_eq!(previous(&root)[0].version, "2.0");
    }

    #[test]
    fn linked_backup_directories_leave_the_live_mod_switch_and_backup_unchanged() {
        for component in [".jaxe", ".jaxe/previous", ".jaxe/previous/lights", ".jaxe/previous/lights/lights"] {
            let mods = Folder::new();
            let root = mods.root();
            mods.lights("lights/", "1.0").unwrap();
            mods.lights("lights/", "2.0").unwrap();
            save_enabled_override(&root, "lights", true).unwrap();
            fs::write(root.join("lights/settings.ini"), "bright").unwrap();
            let before = contents(&mods);
            let away = mods.dir.path().join("away");
            let path = root.join(component);
            fs::rename(&path, &away).unwrap();
            symlink(&away, &path).unwrap();

            assert!(previous(&root).is_empty(), "{component}");
            assert!(mods.lights("lights/", "3.0").is_err(), "{component}");
            assert!(remove(&root, "lights").is_err(), "{component}");
            assert!(restore(&root, "lights").is_err(), "{component}");
            assert!(forget_previous(&root, "lights").is_err(), "{component}");
            if component == ".jaxe" {
                assert!(save_enabled_override(&root, "lights", false).is_err());
            }

            assert_eq!(fs::read_link(&path).unwrap(), away);
            fs::remove_file(&path).unwrap();
            fs::rename(&away, &path).unwrap();
            assert_eq!(contents(&mods), before, "{component}");
            assert!(switched_on(&root, "lights"));
            restore(&root, "lights").unwrap();
            assert_eq!(mods.version().as_deref(), Some("1.0"));
        }
    }

    #[test]
    fn a_renamed_state_directory_does_not_redirect_switch_writes_or_staging() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        let store = Store::lock(&root).unwrap();
        let saved = root.join(".saved");
        let state = root.join(".jaxe");
        let other = mods.dir.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::rename(&state, &saved).unwrap();
        symlink(&other, &state).unwrap();
        let work = store.work_folder().unwrap();
        assert!(saved.join(work.path().file_name().unwrap()).is_dir());
        switch(&store.state, "lights", true).unwrap();
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        drop(work);
        drop(store);
        fs::remove_file(&state).unwrap();
        fs::rename(&saved, &state).unwrap();
        assert!(switched_on(&root, "lights"));
    }

    #[test]
    fn a_renamed_backup_parent_does_not_redirect_a_locked_rotation() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        mods.lights("lights/", "2.0").unwrap();
        let before = contents(&mods);
        let store = Store::lock(&root).unwrap();
        let work = store.work_folder().unwrap();
        let saved = root.join(".jaxe/saved");
        let parent = root.join(".jaxe/previous");
        let other = mods.dir.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::rename(&parent, &saved).unwrap();
        symlink(&other, &parent).unwrap();
        store.set_aside("lights", &root.join("lights"), work.path()).unwrap();
        assert!(saved.join("lights/lights/mod.toml").is_file());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
        store.put_back("lights", &root.join("lights"), work.path());
        drop(work);
        drop(store);
        fs::remove_file(&parent).unwrap();
        fs::rename(&saved, &parent).unwrap();
        assert_eq!(contents(&mods), before);
    }

    #[test]
    fn putting_a_mod_back_brings_back_the_copy_before_it_too() {
        let mods = Folder::new();
        let root = mods.root();
        mods.lights("lights/", "1.0").unwrap();
        mods.lights("lights/", "2.0").unwrap();
        let before = contents(&mods);
        let store = Store::lock(&root).unwrap();
        let work = store.work_folder().unwrap();
        store.set_aside("lights", &root.join("lights"), work.path()).unwrap();
        assert_eq!(previous(&root)[0].version, "2.0");
        store.put_back("lights", &root.join("lights"), work.path());
        drop(work);
        assert_eq!(contents(&mods), before);
    }

    /// Whether the mod `id` is on and starts, as at a start of the title.
    fn loads(root: &Path, id: &str) -> Result<()> {
        let plan = discover(root);
        let found = plan.load_order.iter().map(|&at| &plan.all[at]).find(|found| found.id == id).ok_or("it is not to be loaded")?;
        let mut start = InitEnv::new(root, 0x10000, 0x1000, 0, HostServices::noop(), input::InputState::new());
        let loaded = start.open(found, found.library.as_deref().unwrap())?;
        start.finish(vec![loaded], false, |_| Ok(())).unwrap().shutdown(false);
        Ok(())
    }

    fn lights_with(mods: &Folder, version: &str, library: &[u8]) -> Result<Installed> {
        mods.install(&[("lights/liblights.so", library), ("lights/mod.toml", about(version).as_bytes())])
    }

    #[test]
    fn an_update_the_loader_cannot_use_leaves_the_working_mod_its_switch_and_the_copy_before_it() {
        let mods = Folder::new();
        let root = mods.root();
        lights_with(&mods, "0.9", library()).unwrap();
        save_enabled_override(&root, "lights", true).unwrap();
        fs::write(root.join("lights/settings.ini"), "bright").unwrap();
        lights_with(&mods, "1.0", library()).unwrap();
        loads(&root, "lights").unwrap();
        let before = contents(&mods);

        let mut arm = library().to_vec();
        arm[18] = 183;
        let half = &library()[..library().len() / 2];
        for (library, why) in [
            (built("int lamp(void) { return 1; }"), "no mod entry"),
            (built("int jaxe_mod_entry;"), "no mod entry"),
            (library()[..10].to_vec(), "cut short"),
            (half.to_vec(), "cut short"),
            (library()[..library().len() - 1].to_vec(), "cut short"),
            (arm, "x86-64"),
        ] {
            let error = lights_with(&mods, "2.0", &library).unwrap_err();
            assert!(error.contains(why), "{error:?} should say {why:?}");
            assert_eq!(contents(&mods), before, "{why}");
            assert!(switched_on(&root, "lights"));
            assert_eq!((mods.version().as_deref(), previous(&root)[0].version.as_str()), (Some("1.0"), "0.9"));
            loads(&root, "lights").unwrap();
        }

        let done = lights_with(&mods, "2.0", library()).unwrap();
        assert_eq!((done.replaced.as_deref(), done.kept), (Some("1.0"), 1));
        assert_eq!(mods.read("lights/settings.ini").as_deref(), Some("bright"));
        assert_eq!(previous(&root)[0].version, "1.0");
        loads(&root, "lights").unwrap();
    }

    #[test]
    fn a_zip_with_any_entry_the_loader_takes_is_installed_and_loads() {
        let bare = |mut library: Vec<u8>| {
            library[40..48].fill(0);
            library[58..64].fill(0);
            library
        };
        let mods = Folder::new();
        assert!(lights_with(&mods, "1.0", &bare(built("int lamp(void) { return 1; }"))).unwrap_err().contains("no mod entry"));
        lights_with(&mods, "1.0", &bare(library().to_vec())).unwrap();
        save_enabled_override(&mods.root(), "lights", true).unwrap();
        loads(&mods.root(), "lights").unwrap();

        for code in [
            ENTRY.to_owned(),
            ENTRY.replace("jaxe_", "other_"),
            "_Bool jaxe_mod_v2(void) { return 1; }".to_owned(),
            "_Bool jaxe_mod_v1(void) { return 1; }".to_owned(),
            "_Bool other_mod_v2(void) { return 1; } _Bool other_mod_v1(void) { return 1; }".to_owned(),
            "__asm__(\".globl jaxe_mod_entry\\njaxe_mod_entry: mov $1, %eax\\nret\");".to_owned(),
        ] {
            let mods = Folder::new();
            lights_with(&mods, "1.0", &built(&code)).unwrap_or_else(|why| panic!("{code}: {why}"));
            save_enabled_override(&mods.root(), "lights", true).unwrap();
            loads(&mods.root(), "lights").unwrap_or_else(|why| panic!("{code}: {why}"));
        }
    }

    #[test]
    fn a_helper_program_stays_one_but_gains_no_other_mode_bit() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("lights/liblights.so", SimpleFileOptions::default()).unwrap();
        zip.write_all(library()).unwrap();
        zip.start_file("lights/helper", SimpleFileOptions::default().unix_permissions(0o4777)).unwrap();
        let mods = Folder::new();
        mods.install_bytes(&zip.finish().unwrap().into_inner()).unwrap();
        let mode = mods.root().join("lights/helper").metadata().unwrap().permissions().mode();
        assert_eq!((mode & 0o111 != 0, mode & 0o7022), (true, 0));
    }
}
