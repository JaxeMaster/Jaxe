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
    DiscoveredMod, Manifest, ModStatus, STATE_DIR, StateFile, discover, is_valid_mod_id, legacy_library, load_state,
    read_manifest, validate_package_library, windows_library,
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
    let _lock = StateFile::lock(root).map_err(|error| format!("{error:#}"))?;
    let work = work_folder(root)?;
    let staged = work.path().join("new");
    unpack(&mut archive, &files, &package, &staged)?;
    let (manifest, library) = check(&staged)?;

    let id = choose_id(root, &package, &manifest, &library)?;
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
    let older = if there { Some(target.clone()) } else { previous_entry(root, &id).filter(|path| path.is_dir()) };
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
    switch(root, &id, current.is_some_and(|found| found.enabled))?;
    if there && fs::read_dir(&target).is_ok_and(|mut entries| entries.next().is_none()) {
        fs::remove_dir(&target).map_err(failed(target.display()))?;
    } else if there {
        set_aside(root, &id, &target, work.path())?;
    }
    if let Err(error) = fs::rename(&staged, &target) {
        if there && let Some(old) = previous_entry(root, &id) {
            let _ = fs::rename(old, &target);
        }
        return Err(failed(target.display())(error));
    }
    Ok(installed)
}

/// Takes the mod out of the folder and switches it off. [`restore`] brings it back.
pub fn remove(root: &Path, id: &str) -> Result<()> {
    let _lock = StateFile::lock(root).map_err(|error| format!("{error:#}"))?;
    let place = place(root, id)?.ok_or("it is no longer in the mods folder")?;
    let work = work_folder(root)?;
    set_aside(root, id, &place, work.path())?;
    switch(root, id, false)
}

/// Puts the previous copy of a mod back. A copy in the folder now becomes the previous one, so doing it again undoes it.
pub fn restore(root: &Path, id: &str) -> Result<()> {
    let _lock = StateFile::lock(root).map_err(|error| format!("{error:#}"))?;
    let place = place(root, id)?;
    let old = previous_entry(root, id).ok_or("there is no previous copy")?;
    let name = old.file_name().ok_or("there is no previous copy")?.to_owned();
    let work = work_folder(root)?;
    let taken = work.path().join("restored");
    fs::rename(&old, &taken).map_err(failed(old.display()))?;
    if let Some(place) = &place
        && let Err(error) = set_aside(root, id, place, work.path())
    {
        let _ = fs::rename(&taken, &old);
        return Err(error);
    }
    let target = root.join(&name);
    if let Err(error) = fs::rename(&taken, &target) {
        if let (Some(place), Some(newer)) = (&place, previous_entry(root, id)) {
            let _ = fs::rename(newer, place);
        }
        let _ = fs::create_dir_all(previous_folder(root, id)).and_then(|()| fs::rename(&taken, &old));
        return Err(failed(target.display())(error));
    }
    let _ = fs::remove_dir(previous_folder(root, id));
    // What the other copy did at the last start is not this one's: `last_failure` goes by when the file changed.
    let library = if target.is_dir() { read_package(&target).map(|(_, library)| library) } else { Some(target) };
    if let Some(library) = library
        && let Ok(meta) = library.metadata()
    {
        let _ = fs::set_permissions(&library, meta.permissions());
    }
    Ok(())
}

/// Deletes the previous copy of a mod for good.
pub fn forget_previous(root: &Path, id: &str) -> Result<()> {
    let _lock = StateFile::lock(root).map_err(|error| format!("{error:#}"))?;
    if !is_valid_mod_id(id) {
        return Err(format!("invalid mod id '{id}'"));
    }
    let folder = previous_folder(root, id);
    fs::remove_dir_all(&folder).map_err(failed(folder.display()))
}

/// The copies [`restore`] can bring back, by mod id.
pub fn previous(root: &Path) -> Vec<Previous> {
    let Ok(entries) = fs::read_dir(root.join(STATE_DIR).join(PREVIOUS)) else {
        return Vec::new();
    };
    let mut found: Vec<Previous> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.to_owned();
            let old = previous_entry(root, &id)?;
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
fn find_package(files: &[Entry]) -> Result<PathBuf> {
    let folders = |wanted: &dyn Fn(&Path) -> bool| -> BTreeSet<PathBuf> {
        let found: Vec<&Path> = files.iter().filter(|file| wanted(&file.path)).filter_map(|file| file.path.parent()).collect();
        let top = found.iter().map(|folder| folder.components().count()).min();
        found.into_iter().filter(|folder| Some(folder.components().count()) == top).map(Path::to_owned).collect()
    };
    let has = |extension: &str| files.iter().any(|file| file.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension)));
    let mut found = folders(&|path| path.file_name().is_some_and(|name| name == MANIFEST));
    if found.is_empty() {
        found = folders(&|path| path.extension().is_some_and(|ext| ext == "so"));
    }
    match (found.pop_first(), found.is_empty()) {
        (Some(folder), true) => Ok(folder),
        (Some(_), false) => Err("it holds more than one mod. Install them one zip at a time".to_owned()),
        (None, _) if has("asi") || has("dll") => {
            Err("this mod is made for Windows. Jaxe on Linux needs the mod's Linux version (.so)".to_owned())
        }
        (None, _) if has("luau") || has("lua") => {
            Err("this is a script for VISE. Put it in the VISE scripts folder instead".to_owned())
        }
        (None, _) => Err("there is no Linux mod (.so) in it".to_owned()),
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
    match super::exports::refusal(&library) {
        Some(why) => Err(why),
        None => Ok((manifest, library)),
    }
}

/// The folder the mod goes to. A mod that is already there under another folder name is updated where it is, since many
/// zips name their folder after the version.
fn choose_id(root: &Path, package: &Path, manifest: &Manifest, library: &Path) -> Result<String> {
    let folder = package.file_name().and_then(|name| name.to_str()).filter(|id| is_valid_mod_id(id));
    let plan = discover(root);
    let packaged = |found: &&DiscoveredMod| found.dir != root;
    if folder.is_some_and(|id| plan.all.iter().filter(packaged).any(|found| found.id == id)) {
        return Ok(folder.unwrap_or_default().to_owned());
    }
    if manifest.name.is_some() {
        let mut same = plan.all.iter().filter(packaged).filter(|found| {
            found.manifest_name == manifest.name
                && found.library.as_deref().and_then(Path::file_name) == library.file_name()
        });
        if let (Some(found), None) = (same.next(), same.next()) {
            return Ok(found.id.clone());
        }
    }
    let stem = library.file_stem().and_then(|name| name.to_str()).unwrap_or_default();
    let named = stem.strip_prefix("lib").filter(|rest| !rest.is_empty()).unwrap_or(stem).replace('_', "-");
    let id = folder.map_or(named, str::to_owned);
    if is_valid_mod_id(&id) { Ok(id) } else { Err(format!("invalid mod id '{id}'")) }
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

fn work_folder(root: &Path) -> Result<tempfile::TempDir> {
    let folder = root.join(STATE_DIR);
    tempfile::Builder::new().prefix("install-").tempdir_in(&folder).map_err(failed(folder.display()))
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
    if found.dir != root {
        return Ok(Some(found.dir));
    }
    Ok(Some(found.library.unwrap_or_else(|| root.join(format!("{id}.so")))))
}

fn previous_folder(root: &Path, id: &str) -> PathBuf {
    root.join(STATE_DIR).join(PREVIOUS).join(id)
}

/// The folder or library [`set_aside`] put away for `id`.
fn previous_entry(root: &Path, id: &str) -> Option<PathBuf> {
    if !is_valid_mod_id(id) {
        return None;
    }
    let mut entries = fs::read_dir(previous_folder(root, id)).ok()?.flatten();
    entries.next().map(|entry| entry.path())
}

/// Moves the mod at `place` to where [`restore`] finds it. An older copy there goes to `work`, to be deleted with it.
fn set_aside(root: &Path, id: &str, place: &Path, work: &Path) -> Result<()> {
    let folder = previous_folder(root, id);
    let older = work.join("older");
    let had = folder.exists();
    if had {
        fs::rename(&folder, &older).map_err(failed(folder.display()))?;
    }
    let name = place.file_name().ok_or("invalid mod folder")?;
    let moved = fs::create_dir_all(&folder).and_then(|()| fs::rename(place, folder.join(name)));
    moved.map_err(|error| {
        let _ = fs::remove_dir(&folder);
        if had {
            let _ = fs::rename(&older, &folder);
        }
        failed(place.display())(error)
    })
}

/// [`super::packages::save_enabled_override`] for a caller that holds the lock.
fn switch(root: &Path, id: &str, on: bool) -> Result<()> {
    let mut state = load_state(root);
    state.enabled.insert(id.to_owned(), on);
    state.save(root).map_err(|error| format!("{error:#}"))
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};
    use std::os::unix::fs::PermissionsExt;

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use crate::mods::{save_enabled_override, switched_on};

    use super::*;

    const LIBRARY: &[u8] = b"\x7fELF of a mod";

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
                (&format!("{folder}liblights.so"), LIBRARY),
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
        fs::write(root.join("lights.so"), LIBRARY).unwrap();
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
            zip.write_all(LIBRARY).unwrap();
            zip.add_symlink("lights/data", "/etc", SimpleFileOptions::default()).unwrap();
            zip.finish().unwrap().into_inner()
        };
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"not a zip".to_vec(), "this is not a zip file"),
            (link, "a link"),
            (zipped(&[("lights/liblights.so", LIBRARY), ("lights/../../evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("lights/liblights.so", LIBRARY), ("/tmp/evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("lights/liblights.so", LIBRARY), ("lights\\..\\..\\evil.txt", b"")]), "outside its own folder"),
            (zipped(&[("Lights.asi", b"MZ"), ("readme.txt", b"")]), "made for Windows"),
            (zipped(&[("lights.luau", b"")]), "VISE scripts folder"),
            (zipped(&[("readme.txt", b"")]), "no Linux mod"),
            (zipped(&[("lights/mod.toml", toml), ("lights/src/lib.rs", b"")]), "ready-built"),
            (zipped(&[("lights/mod.toml", toml), ("lights/liblights.so", b"MZ of Windows")]), "not a Linux library"),
            (zipped(&[("lights/mod.toml", newer.as_bytes()), ("lights/liblights.so", LIBRARY)]), "newer Jaxe"),
            (zipped(&[("a/mod.toml", toml), ("a/liblights.so", LIBRARY), ("b/mod.toml", toml)]), "more than one mod"),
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

    #[test]
    fn a_helper_program_stays_one_but_gains_no_other_mode_bit() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("lights/liblights.so", SimpleFileOptions::default()).unwrap();
        zip.write_all(LIBRARY).unwrap();
        zip.start_file("lights/helper", SimpleFileOptions::default().unix_permissions(0o4777)).unwrap();
        let mods = Folder::new();
        mods.install_bytes(&zip.finish().unwrap().into_inner()).unwrap();
        let mode = mods.root().join("lights/helper").metadata().unwrap().permissions().mode();
        assert_eq!((mode & 0o111 != 0, mode & 0o7022), (true, 0));
    }
}
