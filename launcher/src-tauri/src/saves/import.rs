//! `Import-SaveFrom`: takes a save from a folder, a zip or another install, checks a copy of it, and puts that in place.
//! What comes from elsewhere is not trusted: no links, no odd names in a zip, limits for its size.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{Local, NaiveDate, TimeZone};

use super::slots::{self, Slot, has_saves, name_of, slot_name};
use super::tree::{self, Links, Stage};
use super::{Place, closed, swap};
use crate::files::{self, is_link, passes_link};
use crate::text;
use crate::ui::{Console, Done, Kind, Stop, Ui};

/// More than any save has, unpacked.
const LARGEST: u64 = 4 << 30;
const MOST: usize = 100_000;

pub struct Imported {
    pub slots: Vec<Slot>,
    /// Where the saves that were there went.
    pub backup: Option<PathBuf>,
}

/// A launcher that `jaxe.ps1` keeps out.
pub fn is_excluded(path: &Path) -> bool {
    path.to_string_lossy().to_lowercase().contains("blyatware")
}

/// Imports and tells the player how it went. `restore`: `from` is one of the player's own backups.
pub fn run(place: &Place, from: &Path, restore: bool, ui: &dyn Ui) -> Done {
    let imported = import(place, from, restore, ui).map_err(|stop| match stop {
        Stop::Cancelled => Stop::Cancelled,
        Stop::Failed(lines) => {
            let mut lines = lines.into_iter();
            let why = lines.next().unwrap_or_else(|| text!("app.actionFailed"));
            let first = if restore {
                text!("saves.restoreFailed", why)
            } else {
                text!("saves.importFailed", why)
            };
            Stop::Failed([first].into_iter().chain(lines).collect())
        }
    })?;
    let mut lines = vec![if restore {
        text!("saves.restored")
    } else {
        text!("saves.imported")
    }];
    for slot in &imported.slots {
        if let Some(version) = &slot.recovered {
            lines.push(text!("msg.saveRecovered", &slot.name, version));
        }
    }
    if let Some(backup) = &imported.backup {
        lines.push(text!("saves.previous", &backup.display()));
    }
    ui.say(Kind::Info, lines);
    Ok(())
}

pub fn import(place: &Place, from: &Path, restore: bool, ui: &dyn Ui) -> Done<Imported> {
    // Before the copy, which takes a while, and again before anything is moved.
    closed(text!("saves.close"))?;
    let is_file = fs::metadata(from)?.is_file();
    if !restore && is_excluded(from) {
        return Err(text!("saves.excluded").into());
    }
    let stage = Stage::new(&place.data, ".import-")?;
    let ends = |ending: &str| {
        from.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ending))
    };
    let base = if is_file && ends("exe") {
        beside_program(from, &place.title)?
    } else if is_file && ends("zip") {
        let to = stage.path().join("in");
        unpack(from, &to)?;
        to
    } else {
        from.to_owned()
    };
    let title = &place.title;
    let saves = [
        base.join("data").join(title),
        base.join(title),
        base.clone(),
    ]
    .map(|folder| folder.join("saves"))
    .into_iter()
    .find(|saves| saves.is_dir() || tree::is_dead(saves))
    .unwrap_or_else(|| base.clone());
    if tree::is_inside(&saves, &place.saves()) {
        return Err(text!("saves.isActive").into());
    }

    let links = if restore {
        Links::Follow
    } else {
        Links::Refuse
    };
    let source = Source { base, saves, links };
    let ready = stage.path().join("saves");
    let account = ready.join(place.account());
    let theirs = source.saves.join(place.account());
    let mut storage = source.storage();
    if theirs.is_dir() && restore {
        tree::copy(&source.saves, &ready, links, ui)?;
    } else if theirs.is_dir() {
        // Only the account and the title the player saw. Others have theirs in the same folder.
        source.check(&theirs)?;
        tree::copy(&theirs, &account, links, ui)?;
    } else {
        let loose = source.loose(stage.path())?;
        tree::make_all(&account)?;
        for slot in &loose.slots {
            let name = slot.file_name().unwrap_or_default();
            tree::copy(slot, &account.join(name), links, ui)?;
        }
        storage = storage.or(loose.storage);
    }
    let slots = slots::read(&account, false)?;
    let story = slots.iter().any(|slot| slots::is_story(&slot.name));
    if slots.is_empty() || !restore && !story {
        return Err(text!("saves.noStory").into());
    }
    if let Some(storage) = storage.filter(|s| s.is_dir() || tree::is_dead(s)) {
        source.check(&storage)?;
        tree::copy(&storage, &stage.path().join("storage"), links, ui)?;
    }
    // Backups of older launchers have only the saves. With those the storage stays.
    let mark = source.saves.with_file_name(swap::NO_STORAGE);
    let clear_storage = restore && tree::is_there(&mark);
    ui.check()?;
    let backup = swap::install(place, stage.path(), clear_storage, ui)?;
    Ok(Imported { slots, backup })
}

/// The data folder of the install a `jaxe.exe` belongs to: beside it, or beside the `bin` it is in.
fn beside_program(program: &Path, title: &str) -> Done<PathBuf> {
    let found = program
        .ancestors()
        .skip(1)
        .take(2)
        .map(|folder| folder.join("data").join(title))
        .find(|data| tree::is_there(&data.join("saves")));
    Ok(found.ok_or_else(|| text!("saves.noneBeside"))?)
}

struct Source {
    /// What the player picked. It may be reached through a link, below it there may be none.
    base: PathBuf,
    /// The folder with the accounts, or whatever was picked when there is none.
    saves: PathBuf,
    links: Links,
}

/// Slots without an account's folder around them, as in a preset.
struct Loose {
    slots: Vec<PathBuf>,
    storage: Option<PathBuf>,
}

impl Source {
    /// Fails for a folder that is or passes a link.
    fn check(&self, path: &Path) -> Done {
        let linked = path != self.base && is_link(path) || passes_link(&self.base, path);
        if linked && self.links == Links::Refuse {
            return Err(text!("saves.linked").into());
        }
        Ok(())
    }

    /// The storage these saves were made with, beside a folder named `saves`.
    fn storage(&self) -> Option<PathBuf> {
        let named = name_of(&self.saves).eq_ignore_ascii_case("saves");
        named.then(|| self.saves.with_file_name("storage"))
    }

    /// Looks for slots at any depth. They must be in one folder, or it is not known whose they are.
    fn loose(&self, stage: &Path) -> Done<Loose> {
        if tree::is_inside(stage, &self.saves) {
            return Err(text!("saves.pickSpecific").into());
        }
        self.check(&self.saves)?;
        let (mut slots, mut storage, mut linked) = (vec![], None, false);
        let whole = slots::walk(&self.saves, self.links, |folder| {
            linked |= is_link(folder);
            let name = name_of(folder);
            if slot_name(&name).is_some() {
                slots.push(folder.to_owned());
            } else if storage.is_none() && name.eq_ignore_ascii_case("storage") {
                storage = Some(folder.to_owned());
            }
            true
        })?;
        // Behind a link there may be more slots. An import never leaves some out without a word.
        if linked && self.links == Links::Refuse {
            return Err(text!("saves.linked").into());
        }
        if !whole {
            return Err(text!("saves.tooMany").into());
        }
        if slots.iter().any(|slot| is_excluded(slot)) {
            return Err(text!("saves.excluded").into());
        }
        let folders: HashSet<_> = slots.iter().map(|slot| slot.parent()).collect();
        match folders.len() {
            0 => Err(text!("saves.noSlots").into()),
            1 => Ok(Loose { slots, storage }),
            _ => Err(text!("saves.manyProfiles").into()),
        }
    }
}

/// Unpacks a zip with the times of its files, one of which the game shows as the time of the save.
fn unpack(zip: &Path, to: &Path) -> Done {
    let mut archive = zip::ZipArchive::new(File::open(zip)?).map_err(io::Error::from)?;
    if archive.len() > MOST {
        return Err(text!("saves.tooMany").into());
    }
    if files::has_name_twice(zip, &archive)? {
        return Err(text!("saves.badZip").into());
    }
    let mut names = HashSet::new();
    let mut times = vec![];
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(io::Error::from)?;
        let Some(path) = files::entry_path(entry.name()).filter(|_| entry.is_file()) else {
            // `files::unzip` refuses the ones that are not allowed.
            continue;
        };
        // On Windows both would be one file, and the later one would win.
        if !names.insert(path.to_string_lossy().to_lowercase()) {
            return Err(text!("saves.badZip").into());
        }
        times.push((to.join(path), entry.last_modified().and_then(time_of)));
    }
    drop(archive);
    files::unzip(zip, to, LARGEST)?;
    for (path, time) in times {
        if let Some(time) = time {
            File::options().write(true).open(path)?.set_modified(time)?;
        }
    }
    Ok(())
}

/// A zip has local times.
fn time_of(time: zip::DateTime) -> Option<SystemTime> {
    let date = NaiveDate::from_ymd_opt(time.year().into(), time.month().into(), time.day().into())?;
    let time = date.and_hms_opt(
        time.hour().into(),
        time.minute().into(),
        time.second().into(),
    )?;
    Some(Local.from_local_datetime(&time).earliest()?.into())
}

/// `Install-BundledSave`: the zip in the install's `saves` folder, when the player has no save yet.
pub fn bundled(place: &Place, root: &Path) -> Done {
    if has_saves(&place.saves())? {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(root.join("saves")) else {
        return Ok(());
    };
    let zips = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let zip = zips
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        })
        .min_by_key(|path| name_of(path).to_lowercase());
    if let Some(zip) = zip
        && let Err(Stop::Failed(lines)) = import(place, &zip, false, &Console)
    {
        for line in lines {
            eprintln!("Import failed. {}", line.english());
        }
    }
    Ok(())
}
