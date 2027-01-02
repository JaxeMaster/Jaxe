//! A mod of the player's own from a file: a `.dll`, an `.asi`, or a `.zip` with one. The file is picked in a dialog of
//! Windows or dropped on the window, so its path never comes from the page. A copy of it is looked at first, in a
//! folder of its own in `addons`, and the page shows what it is and what it would do. Only that copy is added, after a
//! tick and a click: all of it or nothing, into `<install>\mods`, with a record of what came with it (`added.rs`).
//!
//! `order.ini` stays the switch for a mod, and nothing here writes it. How the top of a zip is found and how the version
//! resource is read are after `mods.rs` of the vicity launcher (GPL-3.0-or-later).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use chrono::SecondsFormat;
use regex::Regex;
use serde::Serialize;

use super::added::{self, Package, is_mod_name, key};
use super::base::Base;
use super::delete::game_closed;
use super::mod_files::Map;
use super::pins::{Mod, pins};
use super::place::{files_in, place_all};
use super::turn::Turn;
use super::{catalog, order};
use crate::ctx::Ctx;
use crate::files::{
    TempDir, copy_while, entry_path, is_invisible, passes_link, sha256, sha256_while, unzip_while,
};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Pick, Stop, Ui};

/// How much a picked file may hold.
#[derive(Clone, Copy)]
pub struct Limits {
    pub bytes: u64,
    pub files: usize,
}

/// More than any mod has; this only keeps a wrong file from filling the drive.
const LIMITS: Limits = Limits {
    bytes: 4 << 30,
    files: 20_000,
};

/// How many folders deep a file of a zip may be.
const DEEPEST: usize = 32;

/// The endings of the files that can be added.
const ENDINGS: [&str; 3] = ["dll", "asi", "zip"];

/// A `.dll` or `.asi` that the engine would load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Loaded {
    pub name: String,
    pub size: u64,
    /// From its version resource, empty when it has none.
    pub version: String,
    pub product: String,
    pub sha256: String,
}

/// What an add would do, for the page to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Names this look at the file from now on.
    pub id: u64,
    /// The name of the file that was picked, its bytes and its SHA-256.
    pub source: String,
    pub size: u64,
    pub sha256: String,
    pub mods: Vec<Loaded>,
    /// What else would be at the top of `mods`, a folder with `\` at its end.
    pub with: Vec<String>,
    /// All that would be put into `mods`.
    pub files: usize,
    pub bytes: u64,
    /// Files that are there now, as `mods\name`.
    pub replaces: Vec<String>,
    /// Mods here that another added mod came with too, each with that mod: `common.dll` and `Other.asi`.
    pub shared: Vec<(String, String)>,
    /// Mods of the same name in the other folders, which the engine then leaves out.
    pub shadows: Vec<String>,
    /// Mods that Mod Order has turned off.
    pub off: Vec<String>,
}

/// A copy of the picked file, as it would be added.
pub struct Staged {
    dir: TempDir,
    /// The folder of the copy whose content goes into `mods`.
    root: PathBuf,
    /// Every file below `root`, and the SHA-256 of each as it was when the player was shown them.
    files: Vec<PathBuf>,
    hashes: Vec<String>,
    pub plan: Plan,
}

/// Whether a file that was dropped on the window is one to look at.
pub fn is_offered(path: &Path) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| ENDINGS.iter().any(|own| e.eq_ignore_ascii_case(own)))
}

/// The first step: asks for a file, unless one was dropped, and shows what adding it would do.
pub fn pick(ctx: &Arc<Ctx>, ui: &dyn Ui, dropped: Option<PathBuf>) -> Done<Option<Text>> {
    let base = Base::of(ctx);
    let staged = pick_in(&base, ui, dropped)?;
    let before = base.session().adding.replace(Arc::new(staged));
    super::refresh(ctx);
    drop(before);
    Ok(None)
}

pub fn pick_in(base: &Base, ui: &dyn Ui, dropped: Option<PathBuf>) -> Done<Staged> {
    game_closed(base, ui)?;
    let ask = || {
        ui.pick(Pick {
            title: Some(text!("addons.add.pick")),
            filter: Some(("Mods", &ENDINGS)),
            ..Pick::default()
        })
    };
    let source = dropped.or_else(ask).ok_or(Stop::Cancelled)?;
    stage(base, ui, &source)
}

/// The launcher closes: the copy that was looked at goes with it.
pub fn end(ctx: &Arc<Ctx>) {
    let gone = Base::of(ctx).session().adding.take();
    drop(gone);
}

/// The second step, after the tick and the click.
pub fn confirmed(ctx: &Arc<Ctx>, ui: &dyn Ui, staged: &Staged) -> Done<Option<Text>> {
    let base = Base::of(ctx);
    add(&base, ui, staged)?;
    forget(ctx, staged.plan.id);
    let names: Vec<_> = staged.plan.mods.iter().map(|m| m.name.as_str()).collect();
    let names = names.join(", ");
    Ok(Some(if ctx.settings().is("Mods", "Off") {
        text!("addons.add.doneOff", &names)
    } else {
        text!("addons.add.done", &names)
    }))
}

/// The page is done with a look at a file: its copy goes.
pub fn forget(ctx: &Arc<Ctx>, id: u64) {
    let base = Base::of(ctx);
    let mut session = base.session();
    if session.adding.as_ref().is_some_and(|s| s.plan.id == id) {
        // Deleting a large copy takes a while, and a drag over the window asks for the session on the main thread.
        let gone = session.adding.take();
        drop(session);
        super::refresh(ctx);
        drop(gone);
    }
}

fn refused(text: Text) -> Stop {
    Stop::Failed(vec![text])
}

fn too_large() -> Stop {
    refused(text!(
        "addons.add.tooLarge",
        &(LIMITS.bytes >> 30),
        &LIMITS.files
    ))
}

/// A name that shows as it is: without letters that cannot be seen, which can make it look like another.
fn is_visible(name: &str) -> Done {
    if !name.contains(is_invisible) {
        return Ok(());
    }
    let seen: String = name.chars().filter(|c| !is_invisible(*c)).collect();
    Err(refused(text!("addons.add.hidden", &seen)))
}

/// Why a zip was not unpacked, in the player's language: `files::unzip` says it in English.
fn zip_refusal(error: &io::Error) -> Stop {
    let told = error.to_string();
    let invalid = error.kind() == io::ErrorKind::InvalidData;
    refused(match () {
        () if invalid && told.contains("same name") => text!("addons.add.zipTwice"),
        () if invalid && told.contains("not allowed") => text!("addons.add.zipName"),
        () if invalid && told.contains("too large") => return too_large(),
        () => text!("addons.add.zipBroken", &told),
    })
}

/// Whether the names of a zip can be unpacked: not endlessly deep, and none twice in other letters, `Foo.ini` and
/// `foo.INI`, of which Windows would keep the last.
fn zip_names(archive: &zip::ZipArchive<File>) -> Done {
    let mut seen = HashSet::new();
    for name in archive.file_names() {
        if name
            .trim_end_matches(['/', '\\'])
            .split(['/', '\\'])
            .count()
            > DEEPEST + 1
        {
            return Err(refused(text!("addons.add.zipDeep", &DEEPEST)));
        }
        if !name.ends_with(['/', '\\']) && !seen.insert(key(name)) {
            return Err(refused(text!("addons.add.zipTwice")));
        }
    }
    Ok(())
}

/// A copy of at most `most` bytes, and how many it has.
fn copy_limited(ui: &dyn Ui, from: &Path, to: &Path, most: u64) -> Done<u64> {
    #[cfg(windows)]
    let marker = crate::files::DownloadMarker::read(from)?;
    let mut copy = File::create_new(to)?;
    let size = copy_while(File::open(from)?, &mut copy, most, &|| !ui.cancelled());
    ui.check()?;
    let size = size?;
    if size > most {
        return Err(too_large());
    }
    #[cfg(windows)]
    marker.apply(to)?;
    Ok(size)
}

/// The names in a folder, sorted.
fn names_in(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

fn has_mod(dir: &Path) -> bool {
    names_in(dir)
        .iter()
        .any(|name| is_mod_name(name) && dir.join(name).is_file())
}

/// The folder of an unpacked zip whose content belongs into `mods`: its top when a mod is there, otherwise, up to four
/// times, its only folder or its `mods` folder.
fn content_root(top: &Path) -> Option<PathBuf> {
    let mut root = top.to_owned();
    for _ in 0..4 {
        if has_mod(&root) {
            break;
        }
        let names = names_in(&root);
        let inner = match names.as_slice() {
            [one] => Some(one),
            names => names.iter().find(|name| name.eq_ignore_ascii_case("mods")),
        };
        match inner.map(|name| root.join(name)) {
            Some(inner) if inner.is_dir() => root = inner,
            _ => break,
        }
    }
    has_mod(&root).then_some(root)
}

/// Copies the picked file, or unpacks it, into a folder of its own in `addons` and says what adding that would do.
/// Refuses what must not be added.
pub fn stage(base: &Base, ui: &dyn Ui, source: &Path) -> Done<Staged> {
    stage_within(base, ui, source, LIMITS)
}

pub fn stage_within(base: &Base, ui: &dyn Ui, source: &Path, limits: Limits) -> Done<Staged> {
    let no_file = || refused(text!("addons.add.noFile"));
    let name = source.file_name().and_then(|name| name.to_str());
    let name = name.ok_or_else(no_file)?.to_owned();
    if !fs::metadata(source).is_ok_and(|m| m.is_file()) {
        return Err(no_file());
    }
    if !is_offered(source) {
        return Err(refused(text!("addons.add.wrongType")));
    }
    is_visible(&name)?;
    let go_on = || !ui.cancelled();
    let hashed = |file: &Path| {
        let sha = sha256_while(file, &go_on);
        ui.check()?;
        Done::Ok(sha?)
    };
    ui.step(text!("addons.add.reading", &name), None);
    // Beside the add-ons, on the drive of the mods, where `clean_up` finds what a launcher that was stopped left.
    let addons = base.root.join("addons");
    if passes_link(&base.root, &addons) {
        return Err(refused(text!("addons.add.link", &"addons")));
    }
    let dir = TempDir::inside(&addons, "mod-add")?;
    let top = dir.path().join("x");
    fs::create_dir(&top)?;
    let (root, size, sha) = if is_mod_name(&name) {
        // Before it becomes a file name here.
        if entry_path(&name).is_none() {
            return Err(no_file());
        }
        let copy = top.join(&name);
        let size = copy_limited(ui, source, &copy, limits.bytes)?;
        (top, size, hashed(&copy)?)
    } else {
        // What is unpacked is the copy, which no other program changes meanwhile.
        let zip = dir.path().join("picked.zip");
        let size = copy_limited(ui, source, &zip, limits.bytes)?;
        let archive = zip::ZipArchive::new(File::open(&zip)?);
        let archive = archive.map_err(|e| zip_refusal(&io::Error::other(e)))?;
        if archive.len() > limits.files {
            return Err(too_large());
        }
        zip_names(&archive)?;
        drop(archive);
        let unpacked = unzip_while(&zip, &top, limits.bytes, &go_on);
        ui.check()?;
        unpacked.map_err(|e| zip_refusal(&e))?;
        let root = content_root(&top).ok_or_else(|| refused(text!("addons.add.zipNoMod")))?;
        (root, size, hashed(&zip)?)
    };
    let files = files_in(&root)?;
    if files.len() > limits.files {
        return Err(too_large());
    }
    let found = look(base, &files)?;
    let mut mods = vec![];
    for name in names_in(&root) {
        let file = root.join(&name);
        if is_mod_name(&name) && file.is_file() {
            let (version, product) = version_info(&file);
            mods.push(Loaded {
                size: fs::metadata(&file)?.len(),
                sha256: hashed(&file)?,
                name,
                version,
                product,
            });
        }
    }
    let tops: HashSet<_> = files.iter().filter_map(|file| file.iter().next()).collect();
    let with = names_in(&root).into_iter().filter_map(|name| {
        let is_folder = root.join(&name).is_dir();
        let is_loaded = mods.iter().any(|m| m.name == name);
        // An empty folder is not made.
        let is_put = tops.contains(std::ffi::OsStr::new(&name));
        (is_put && !is_loaded).then(|| if is_folder { name + "\\" } else { name })
    });
    let (mut bytes, mut hashes) = (0, vec![]);
    for file in &files {
        let copy = root.join(file);
        // Nothing but files: a zip's links were refused, and a single file was copied as one.
        let size = fs::symlink_metadata(&copy)?;
        if !size.is_file() {
            return Err(no_file());
        }
        bytes += size.len();
        hashes.push(hashed(&copy)?);
    }
    let id = {
        let mut session = base.session();
        session.looks += 1;
        session.looks
    };
    let plan = Plan {
        id,
        source: name,
        size,
        sha256: sha,
        with: with.collect(),
        mods,
        files: files.len(),
        bytes,
        replaces: found.replaces,
        shared: found.shared,
        shadows: found.shadows,
        off: found.off,
    };
    Ok(Staged {
        dir,
        root,
        files,
        hashes,
        plan,
    })
}

/// What the install has to say about files that would go into `mods`.
struct Found {
    replaces: Vec<String>,
    shadows: Vec<String>,
    off: Vec<String>,
    shared: Vec<(String, String)>,
    /// The packages of the record with the same mods, also when those are gone: the new one takes their place.
    earlier: Vec<Package>,
    /// The other packages that are there.
    others: Vec<Package>,
}

/// A path from `mods` on with `/`.
fn slashed(file: &Path) -> String {
    file.to_string_lossy().replace('\\', "/")
}

/// The same as the player reads it.
fn shown(file: &Path) -> String {
    Path::new("mods").join(file).display().to_string()
}

/// What Jaxe puts into `mods` itself.
pub struct Taken {
    maps: Vec<(&'static Mod, Map)>,
    /// The files of the community mods that are installed, and their folders.
    files: HashMap<String, &'static Mod>,
    folders: HashSet<String>,
}

impl Taken {
    pub fn new(base: &Base) -> Self {
        let maps = pins().mods.iter();
        let maps = maps.filter_map(|m| Some((m, Map::new(&m.map).ok()?)));
        let (mut files, mut folders) = (HashMap::new(), HashSet::new());
        for m in &pins().mods {
            let from = catalog::dir(base, m).join("files").join("mods");
            for file in files_in(&from).unwrap_or_default() {
                let parents = file.ancestors().skip(1);
                folders.extend(parents.map(|p| key(&slashed(p))).filter(|p| !p.is_empty()));
                files.insert(key(&slashed(&file)), m);
            }
        }
        Self {
            maps: maps.collect(),
            files,
            folders,
        }
    }

    /// The mod menus, their host, multiplayer, quick save and the mod order: Jaxe brings or writes these itself.
    pub fn is_jaxes(file: &Path) -> bool {
        static VISE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(vise[-_].*\.(asi|dll)|xinput1_4.*\.dll|ViceHook\.dll)$")
                .expect("a fixed pattern")
        });
        let part = |part: &std::ffi::OsStr| part.to_string_lossy().to_lowercase();
        let first = file.iter().next().map(part).unwrap_or_default();
        let own = ["kerosene", "sixm", "kerosene.asi", "sixm_host.dll"];
        let whole = key(&slashed(file));
        own.contains(&first.as_str())
            || ["order.ini", "quicksave.dll"].contains(&whole.as_str())
            || file.iter().any(|name| VISE.is_match(&part(name)))
    }

    /// The community mod that has this file, or that would put one of this name right into `mods`.
    pub fn of_catalogue(&self, file: &Path) -> Option<&'static Mod> {
        let installed = self.files.get(&key(&slashed(file))).copied();
        installed.or_else(|| {
            let name = file.to_str().filter(|_| file.components().count() == 1)?;
            let to = Path::new("mods").join(name);
            let puts = |map: &Map| map.place(name).ok().flatten().is_some_and(|at| at == to);
            self.maps.iter().find(|(_, map)| puts(map)).map(|(m, _)| *m)
        })
    }

    /// Whether a community mod has files in this folder.
    pub fn has_folder(&self, folder: &Path) -> bool {
        self.folders.contains(&key(&slashed(folder)))
    }
}

/// Looks at where the files would go. An error for one that must not be added.
fn look(base: &Base, files: &[PathBuf]) -> Done<Found> {
    let mods = base.mods();
    let taken = Taken::new(base);
    let loaded = |file: &&PathBuf| file.components().count() == 1 && is_mod_name(&slashed(file));
    let loaded: Vec<String> = files.iter().filter(loaded).map(|f| slashed(f)).collect();
    // The same mods are the same mod, in another version. One in common is not enough: it can be a library that
    // several mods bring.
    let is_same =
        |p: &Package| p.mods.len() == loaded.len() && loaded.iter().all(|name| p.has_mod(name));
    let (mut earlier, mut others) = (added::read(base), added::present(base, added::read(base)));
    earlier.retain(|p| is_same(p));
    others.retain(|p| !is_same(p));
    let (mut replaces, mut shared) = (vec![], vec![]);
    for file in files {
        let name = slashed(file);
        is_visible(&name)?;
        // Checked before for a zip, and here once more for all: this becomes a path in the install.
        // Nor a short name of Windows, `KEROSE~1.ASI`, which is another file's second name.
        if entry_path(&name).is_none_or(|path| path != *file) || name.contains('~') {
            return Err(refused(text!("addons.add.noFile")));
        }
        let breaks_order = name.contains(['=', ','])
            || name.starts_with(['#', ';'])
            || name.starts_with(char::is_whitespace);
        if loaded.contains(&name) && breaks_order {
            return Err(refused(text!("addons.add.name", &name)));
        }
        if Taken::is_jaxes(file) {
            return Err(refused(text!("addons.add.managed", &shown(file))));
        }
        if let Some(m) = taken.of_catalogue(file) {
            return Err(refused(text!(
                "addons.add.catalogue",
                &shown(file),
                &m.name
            )));
        }
        for other in others.iter().filter(|p| p.claims(&name)) {
            let owner = other.there(base, &name, &others);
            if !other.has_mod(&name) {
                let owner = owner.unwrap_or(&other.mods[0]);
                return Err(refused(text!("addons.add.owned", &shown(file), owner)));
            }
            shared.extend(owner.map(|owner| (name.clone(), owner.clone())));
        }
        let to = mods.join(file);
        if passes_link(&base.root, &to) {
            return Err(refused(text!("addons.add.link", &shown(file))));
        }
        let in_the_way = || refused(text!("addons.add.inTheWay", &shown(file)));
        match fs::symlink_metadata(&to) {
            Ok(m) if m.is_dir() => return Err(in_the_way()),
            Ok(_) => replaces.push(shown(file)),
            Err(_) => {
                let above = to.ancestors().skip(1).take_while(|a| *a != mods);
                if above.into_iter().any(|a| a.is_file()) {
                    return Err(in_the_way());
                }
            }
        }
    }
    let [_, elsewhere @ ..] = base.mod_folders();
    let mut shadows = vec![];
    for folder in elsewhere {
        let same = loaded.iter().map(|name| folder.join(name));
        shadows.extend(
            same.filter(|file| file.is_file())
                .map(|f| f.display().to_string()),
        );
    }
    let off = loaded.iter().filter(|name| order::is_off(base, name));
    Ok(Found {
        replaces,
        shadows,
        off: off.cloned().collect(),
        shared,
        earlier,
        others,
    })
}

impl Staged {
    /// Whether the copy is still the files that were shown: the same names, each a file and no link, with the same
    /// content.
    fn is_as_shown(&self) -> bool {
        let same = |(file, hash): (&PathBuf, &String)| {
            let copy = self.root.join(file);
            let is_file = fs::symlink_metadata(&copy).is_ok_and(|m| m.is_file());
            is_file && sha256(&copy).is_ok_and(|sha| sha == *hash)
        };
        !passes_link(self.dir.path(), &self.root)
            && files_in(&self.root).is_ok_and(|files| files == self.files)
            && self.files.iter().zip(&self.hashes).all(same)
    }

    /// The folders below `mods` that the add makes, the outer ones first.
    fn new_folders(&self, mods: &Path) -> Vec<PathBuf> {
        let mut folders = BTreeSet::new();
        for file in &self.files {
            let above = file.ancestors().skip(1);
            let above = above.filter(|a| !a.as_os_str().is_empty() && !mods.join(a).exists());
            folders.extend(above.map(Path::to_owned));
        }
        folders.into_iter().collect()
    }

    /// The record after this add: its package in the place of the earlier ones with these mods.
    fn record(&self, found: Found, new_folders: &[PathBuf]) -> Vec<Package> {
        let outer = |file: &Path| {
            let made = |folder: &&PathBuf| file.starts_with(folder);
            // The first is the outermost: they are sorted.
            new_folders.iter().find(made).map(|f| slashed(f) + "/")
        };
        let mut package = Package {
            mods: self.plan.mods.iter().map(|m| m.name.clone()).collect(),
            with: vec![],
            from: self.plan.source.clone(),
            sha256: self.plan.sha256.clone(),
            at: chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        };
        let mut with: Vec<String> = self
            .files
            .iter()
            .filter(|file| !package.has_mod(&slashed(file)))
            .map(|file| outer(file).unwrap_or_else(|| slashed(file)))
            .collect();
        // What an older version of the mod brought stays a part of it.
        with.extend(found.earlier.into_iter().flat_map(|p| p.with));
        let mut seen = HashSet::new();
        let folders: Vec<String> = with
            .iter()
            .filter(|w| w.ends_with('/'))
            .map(|w| key(w))
            .collect();
        let inside = |with: &String| {
            let with = key(with);
            folders.iter().any(|f| with.starts_with(f) && with != *f)
        };
        with.retain(|w| !inside(w) && seen.insert(key(w)));
        package.with = with;
        let mut record = found.others;
        record.push(package);
        record
    }
}

/// Puts the copy into `mods`, all of it or nothing, and writes the record with it. Only what the player was shown: when
/// the folder or the copy is another one by now, nothing is added.
pub fn add(base: &Base, ui: &dyn Ui, staged: &Staged) -> Done {
    game_closed(base, ui)?;
    let _turn = Turn::wait(base, ui)?;
    game_closed(base, ui)?;
    ui.step(text!("addons.add.placing"), None);
    let found = look(base, &staged.files)?;
    let is_same = found.replaces == staged.plan.replaces && found.shared == staged.plan.shared;
    if !is_same || !staged.is_as_shown() {
        return Err(refused(text!("addons.add.changed")));
    }
    if passes_link(&base.root, &added::path(base)) {
        return Err(refused(text!("addons.add.link", &"addons")));
    }
    let not_placed = |e: io::Error| {
        Stop::Failed(vec![
            text!("addons.add.notPlaced"),
            text!("app.fileError", &e),
        ])
    };
    added::keep_damaged(base).map_err(not_placed)?;
    let mods = base.mods();
    let had_mods = mods.is_dir();
    let new_folders = staged.new_folders(&mods);
    let record = staged.dir.path().join("record.json");
    fs::write(&record, added::bytes(staged.record(found, &new_folders)))?;
    let files = staged.files.iter();
    let mut files: Vec<_> = files
        .map(|file| (staged.root.join(file), mods.join(file)))
        .collect();
    files.push((record, added::path(base)));
    fs::create_dir_all(&mods)?;
    place_all(&mods, &files).map_err(|e| {
        // The files are back as they were; the folders that were made for them go too.
        for folder in new_folders.iter().rev() {
            let _ = fs::remove_dir(mods.join(folder));
        }
        if !had_mods {
            let _ = fs::remove_dir(&mods);
        }
        not_placed(e)
    })
}

/// What a version resource says without letters that would change the page, and not endlessly much of it.
#[cfg(any(windows, test))]
pub fn tidy(text: &str) -> String {
    let seen = |c: &char| !c.is_control() && !is_invisible(*c);
    let text: String = text.chars().filter(seen).collect();
    text.trim().chars().take(120).collect()
}

/// A file's version and product name from its version resource, read as data: nothing of the file runs. Empty for a file
/// that has none.
#[cfg(windows)]
fn version_fields(path: &Path) -> (String, String, String) {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let name = wide(path.as_os_str());
    // SAFETY: the names end in a zero and outlive the calls. The buffer is as large as Windows asked for, and what
    // `VerQueryValueW` points to is inside it and read only as far as the length it gives.
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut());
        let mut block = vec![0u8; size as usize];
        if size == 0 || GetFileVersionInfoW(name.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0
        {
            return Default::default();
        }
        let query = |what: &str| {
            let what = wide(std::ffi::OsStr::new(what));
            let (mut at, mut length): (*mut c_void, u32) = (std::ptr::null_mut(), 0);
            let found = VerQueryValueW(block.as_ptr().cast(), what.as_ptr(), &mut at, &mut length);
            // Only what lies in the block: the lengths are the file's own word.
            let (start, end) = (
                block.as_ptr() as usize,
                block.as_ptr() as usize + block.len(),
            );
            let room = end.saturating_sub(at as usize);
            let inside = found != 0 && (start..end).contains(&(at as usize));
            inside.then_some((at.cast_const(), length as usize, room))
        };
        let mut version = String::new();
        if let Some((at, length, room)) = query("\\")
            && length.min(room) >= size_of::<VS_FIXEDFILEINFO>()
        {
            let fixed = at.cast::<VS_FIXEDFILEINFO>().read_unaligned();
            if fixed.dwSignature == 0xFEEF_04BD {
                let (high, low) = (fixed.dwFileVersionMS, fixed.dwFileVersionLS);
                let parts = [high >> 16, high & 0xFFFF, low >> 16, low & 0xFFFF];
                version = parts.map(|part| part.to_string()).join(".");
            }
        }
        // The languages the file names, each with its code page, then the usual ones.
        let mut languages = vec![];
        if let Some((at, length, room)) = query("\\VarFileInfo\\Translation") {
            for i in 0..length.min(room) / 4 {
                let pair = at.cast::<[u16; 2]>().add(i).read_unaligned();
                languages.push(pair);
            }
        }
        languages.extend([[0x0409, 0x04B0], [0x0409, 0x04E4], [0, 0x04B0]]);
        let said = |what: &str| {
            languages.iter().find_map(|[language, page]| {
                let (at, length, room) = query(&format!(
                    "\\StringFileInfo\\{language:04x}{page:04x}\\{what}"
                ))?;
                // This length counts letters.
                let letters =
                    (0..length.min(room / 2)).map(|i| at.cast::<u16>().add(i).read_unaligned());
                let letters: Vec<u16> = letters.take_while(|letter| *letter != 0).collect();
                Some(tidy(&String::from_utf16_lossy(&letters))).filter(|text| !text.is_empty())
            })
        };
        if version.is_empty() {
            version = said("FileVersion").unwrap_or_default();
        }
        (
            version,
            said("ProductName").unwrap_or_default(),
            said("ProductVersion").unwrap_or_default(),
        )
    }
}

#[cfg(not(windows))]
fn version_fields(_: &Path) -> (String, String, String) {
    Default::default()
}

pub fn version_info(path: &Path) -> (String, String) {
    let (version, name, _) = version_fields(path);
    (version, name)
}

pub(super) fn product_version(path: &Path) -> String {
    version_fields(path).2
}
