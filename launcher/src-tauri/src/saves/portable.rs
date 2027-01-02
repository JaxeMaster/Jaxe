//! A save as one file, to take to another PC: `Export-PortableSave` and `Show-PortableSave`.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local, Timelike};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::tree::{self, Entry, Links, Lock, harm, hash};
use super::{Place, closed, import, slots, swap};
use crate::files::{self, is_link, patiently};
use crate::text;
use crate::ui::{Done, Kind, Pick, Picked, Ui};

/// `Show-PortableSave`.
pub fn ask(place: &Place, ui: &dyn Ui, restore: bool) -> Done {
    let what = if restore { Picked::Open } else { Picked::Save };
    let name = (!restore).then(|| format!("jaxe-save-{}.zip", files::stamp()));
    let picked = ui.pick(Pick {
        what,
        filter: Some(("Jaxe save (*.zip)", &["zip"])),
        name,
        ..Pick::default()
    });
    let Some(path) = picked else { return Ok(()) };
    if !restore {
        export(place, &path, ui)?;
        ui.say(Kind::Info, vec![text!("saves.exported")]);
    } else if ui.confirm(vec![text!("saves.replaceConfirm", &path.display())]) {
        import::run(place, &path, true, ui)?;
    }
    Ok(())
}

/// `Export-PortableSave`. The file is read again and compared before it gets its name.
pub fn export(place: &Place, to: &Path, ui: &dyn Ui) -> Done {
    closed(text!("saves.close"))?;
    let here = place.here();
    if tree::is_inside(to, &here) {
        return Err(text!("saves.outside").into());
    }
    if tree::is_there(to) {
        return Err(text!("bindings.exists").into());
    }
    let account = place.saves().join(place.account());
    if !account.is_dir() {
        return Err(text!("saves.noComplete").into());
    }
    let _lock = Lock::take(&here)?;
    if slots::read(&account, false)?.is_empty() {
        return Err(text!("saves.noComplete").into());
    }
    let mut parts = vec![account];
    let storage = here.join("storage");
    if tree::is_there(&storage) {
        parts.push(storage);
    }
    let content = content(&here, &parts)?;
    let name = format!("{}.{}.tmp", slots::name_of(to), tree::new_id());
    let temp = Temp(to.with_file_name(name));
    let hashes = pack(&here, &content, parts.len() == 1, &temp.0, ui)?;
    let unpacked = check(&temp.0)?;
    if unpacked != hashes {
        return Err(text!("saves.copyDiffers").into());
    }
    if self::content(&here, &parts)? != content {
        return Err(text!("saves.changed").into());
    }
    Ok(tree::place(&temp.0, to)?)
}

/// The files of these folders, their paths from `here`. As in the script neither they nor what is in them may be linked.
/// The `saves` folder around the account may.
fn content(here: &Path, parts: &[PathBuf]) -> Done<Vec<Entry>> {
    let mut all = vec![];
    for part in parts {
        if is_link(part) {
            return Err(text!("saves.linked").into());
        }
        for mut entry in tree::list(part, Links::Refuse)? {
            let path = part.join(&entry.path);
            entry.path = path.strip_prefix(here).unwrap_or(&path).to_owned();
            all.push(entry);
        }
    }
    all.retain(|entry| entry.size.is_some());
    Ok(all)
}

/// The name and hash of each entry.
type Hashes = Vec<(String, String)>;

fn pack(here: &Path, content: &[Entry], no_storage: bool, to: &Path, ui: &dyn Ui) -> Done<Hashes> {
    tree::write(to, "")?;
    let mut zip = ZipWriter::new(File::create(to)?);
    let mut hashes = vec![];
    if no_storage {
        let options = SimpleFileOptions::default();
        zip.start_file(swap::NO_STORAGE, options)
            .map_err(io::Error::from)?;
        hashes.push((
            swap::NO_STORAGE.to_owned(),
            hash(&mut io::empty(), |_| Ok(()))?,
        ));
    }
    for (done, entry) in content.iter().enumerate() {
        ui.check()?;
        ui.step(
            text!("saves.copying"),
            Some(done as f64 / content.len() as f64),
        );
        let parts = entry.path.iter().map(|part| part.to_string_lossy());
        let name = parts.collect::<Vec<_>>().join("/");
        let time = entry.changed.and_then(zip_time).unwrap_or_default();
        let options = SimpleFileOptions::default()
            .last_modified_time(time)
            .large_file(entry.size > Some(u32::MAX.into()));
        zip.start_file(&name, options).map_err(io::Error::from)?;
        let harm = harm::file()?;
        let mut file = patiently(|| File::open(here.join(&entry.path)))?;
        let hash = hash(&mut file, |data| harm.write(&mut zip, data))?;
        hashes.push((name, hash));
    }
    zip.finish().map_err(io::Error::from)?.sync_all()?;
    Ok(hashes)
}

fn check(zip: &Path) -> Done<Hashes> {
    let mut archive = ZipArchive::new(File::open(zip)?).map_err(io::Error::from)?;
    let mut hashes = vec![];
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(io::Error::from)?;
        let name = entry.name().to_owned();
        hashes.push((name, hash(&mut entry, |_| Ok(()))?));
    }
    Ok(hashes)
}

/// A zip has local times from 1980 on.
fn zip_time(time: SystemTime) -> Option<zip::DateTime> {
    let time = DateTime::<Local>::from(time);
    let number = |n: u32| u8::try_from(n).ok();
    zip::DateTime::from_date_and_time(
        u16::try_from(time.year()).ok()?,
        number(time.month())?,
        number(time.day())?,
        number(time.hour())?,
        number(time.minute())?,
        number(time.second())?,
    )
    .ok()
}

/// A file that goes when the export does not get to its end.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
