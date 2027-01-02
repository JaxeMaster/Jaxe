//! Putting files in place without ever leaving half of them: whole folders by renaming, files that belong together all
//! or none, single files through a copy beside them.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::SecondsFormat;

use super::base::Base;
use super::turn::Turn;
use crate::files::{self, TempDir, is_link, patiently};
use crate::ui::{Done, Ui};

/// Removes a file or a folder, of a link only the link. Nothing there is fine.
pub fn remove(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Err(e) => Err(e),
        // A link to a folder and one to a file are removed in different ways on Windows.
        Ok(m) if m.is_symlink() => fs::remove_dir(path).or_else(|_| fs::remove_file(path)),
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// A copy with the time of the original, by which files are compared later.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    let time = fs::metadata(from)?.modified()?;
    // Windows keeps the time itself, also for a file that may not be written to.
    if fs::metadata(to)?.modified()? != time {
        File::options().write(true).open(to)?.set_modified(time)?;
    }
    Ok(())
}

/// Copies a file over `to`, or only where there is none. A copy that fails leaves `to` as it was.
pub fn copy_file(from: &Path, to: &Path, over: bool) -> io::Result<()> {
    let folder = to.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let stage = TempDir::inside(folder, "copy")?;
    let new = stage.path().join("new");
    copy(from, &new)?;
    match over {
        true => rename_over(&new, to),
        false => patiently(|| files::move_new(&new, to)),
    }
}

/// Renames a file over one that may not be written to, as `Copy-Item -Force` copies over it. Windows refuses to replace
/// such a file, so it loses that attribute first, and has it back when it stays.
fn rename_over(new: &Path, to: &Path) -> io::Result<()> {
    let protected = fs::symlink_metadata(to)
        .ok()
        .filter(|m| cfg!(windows) && m.is_file() && m.permissions().readonly())
        .map(|m| m.permissions());
    if let Some(protected) = &protected {
        let mut open = protected.clone();
        // Not on Unix, where this would let everyone write.
        #[allow(clippy::permissions_set_readonly_false)]
        open.set_readonly(false);
        fs::set_permissions(to, open)?;
    }
    patiently(|| fs::rename(new, to)).inspect_err(|_| {
        if let Some(protected) = protected {
            let _ = fs::set_permissions(to, protected);
        }
    })
}

/// Every file below `dir` as its path from there.
pub fn files_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    fn walk(dir: &Path, below: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = below.join(entry.file_name());
            if entry.path().is_dir() {
                walk(&entry.path(), &path, found)?;
            } else {
                found.push(path);
            }
        }
        Ok(())
    }
    let mut found = vec![];
    walk(dir, Path::new(""), &mut found)?;
    Ok(found)
}

/// A file with one word in it, "" when it cannot be read.
pub fn read_word(path: &Path) -> String {
    let text = fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    text.trim_start_matches('\u{feff}').trim().to_owned()
}

/// Whether a file was written less than this many hours ago.
pub fn is_recent(stamp: &Path, hours: u64) -> bool {
    let Ok(written) = fs::metadata(stamp).and_then(|m| m.modified()) else {
        return false;
    };
    let age = SystemTime::now().duration_since(written);
    // One from the future counts as new, as it does in the PowerShell launcher.
    age.map_or(true, |age| age < Duration::from_secs(hours * 3600))
}

pub fn mark_checked(stamp: &Path) {
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let _ = files::write_whole(stamp, now.as_bytes());
}

/// Moves a file of the player's out of the way, to `to` or beside it when there is one already.
pub fn keep(file: &Path, to: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(to.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut free = to.to_owned();
    let mut n = 1;
    loop {
        // Never over what is there, also when that has just come: it is the player's, too.
        match patiently(|| files::move_new(file, &free)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            result => return result.map(|()| free),
        }
        let mut name = to.as_os_str().to_owned();
        name.push(format!(".{n}"));
        free = name.into();
    }
}

/// Same size and time, as `robocopy` compares. Hashing gigabytes at every start would take seconds.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let look = |path: &Path| {
        let m = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
        Some((m.len(), m.modified().ok()?))
    };
    let (Some((size, time)), Some((other_size, other_time))) = (look(a), look(b)) else {
        return false;
    };
    let apart = time
        .duration_since(other_time)
        .unwrap_or_else(|e| e.duration());
    size == other_size && apart <= Duration::from_secs(2)
}

/// `robocopy /E`: what is in `from` into `to`, over files that differ, or with `over` off only files that are not there.
/// Files and folders named in `skip` stay out. One that fails does not stop the others; the first error is returned.
pub fn merge(from: &Path, to: &Path, over: bool, skip: &[&str]) -> io::Result<()> {
    let mut result = Ok(());
    for path in files_in(from)? {
        let named = |part: &std::ffi::OsStr| skip.iter().any(|s| part.eq_ignore_ascii_case(s));
        let (new, old) = (from.join(&path), to.join(&path));
        if path.iter().any(named)
            || if over {
                same_file(&new, &old)
            } else {
                old.exists()
            }
        {
            continue;
        }
        if let Err(e) = copy_file(&new, &old, over) {
            result = result.and(Err(e));
        }
    }
    result
}

/// A folder that is only ever replaced as a whole. The new one is made beside it, in a folder of a name that no other
/// launcher uses, and the one that was there waits as `<name>.old` until the new one has its place.
pub struct Slot {
    pub live: PathBuf,
    pub old: PathBuf,
}

impl Slot {
    pub fn new(live: PathBuf) -> Self {
        let mut old = live.clone().into_os_string();
        old.push(".old");
        let old = old.into();
        Self { live, old }
    }

    /// Puts the old folder back where an earlier launcher stopped between the two renamings of `install`.
    pub fn restore(&self, base: &Base, ui: &dyn Ui, is_whole: impl Fn(&Path) -> bool) -> Done {
        let is_cut_off = || !self.live.exists() && is_whole(&self.old);
        if is_cut_off() {
            // In the turn of another launcher it is only in work.
            let _turn = Turn::wait(base, ui)?;
            if is_cut_off() {
                let _ = fs::rename(&self.old, &self.live);
            }
        }
        Ok(())
    }

    /// `fill` makes the new folder and says whether it is good. Any failure leaves the folder that was there. The old
    /// one is left in `old` for the caller to remove.
    pub fn install(&self, _: &Turn, fill: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        let (Some(folder), Some(name)) = (self.live.parent(), self.live.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let had = self.live.exists();
        // Only while there is a live folder: without one the old folder is the last copy left.
        if had {
            remove(&self.old)?;
        }
        let stage = TempDir::inside(folder, &name.to_string_lossy())?;
        let new = stage.path().join("new");
        fs::create_dir(&new)?;
        fill(&new)?;
        if had {
            patiently(|| fs::rename(&self.live, &self.old))?;
        }
        // A folder is renamed as one or stays as it was, also when a file in it is open.
        patiently(|| fs::rename(&new, &self.live)).inspect_err(|_| {
            if had && !self.live.exists() {
                let _ = fs::rename(&self.old, &self.live);
            }
        })
    }
}

/// Removes the folders that a `TempDir::inside(folder, name)` of a launcher that was stopped left there, once nobody can
/// still be at work in them: no download may take longer than an hour.
pub fn remove_left(folder: &Path, name: &str, now: SystemTime) {
    const DAY: Duration = Duration::from_secs(24 * 3600);
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let is_ours = |file: &str| {
        let rest = file
            .strip_prefix("jaxe-")
            .and_then(|f| f.strip_prefix(name));
        let numbers = rest.and_then(|rest| rest.strip_prefix('-')?.split_once('-'));
        numbers.is_some_and(|(process, count)| is_number(process) && is_number(count))
    };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // The type of the entry itself: a link is no folder.
        let is_folder = entry.file_type().is_ok_and(|t| t.is_dir());
        let is_old = || {
            let age = now.duration_since(newest(&entry.path())?);
            io::Result::Ok(age.is_ok_and(|age| age > DAY))
        };
        if is_folder && entry.file_name().to_str().is_some_and(is_ours) && is_old().unwrap_or(false)
        {
            let _ = remove(&entry.path());
        }
    }
}

/// When something in a folder changed last.
fn newest(path: &Path) -> io::Result<SystemTime> {
    let m = fs::symlink_metadata(path)?;
    let mut time = m.modified()?;
    if m.is_dir() {
        for entry in fs::read_dir(path)? {
            time = time.max(newest(&entry?.path())?);
        }
    }
    Ok(time)
}

/// `Install-PackageFiles`: files that belong together, all or none. Every copy is made in a folder inside `near`, on the
/// same drive, before the first live file is touched.
pub fn place_all(near: &Path, files: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    let stage = TempDir::inside(near, "package")?;
    let at = |kind: &str, i: usize| stage.path().join(format!("{kind}{i}"));
    for (i, (from, _)) in files.iter().enumerate() {
        copy(from, &at("new", i))?;
    }
    let (mut saved, mut written) = (vec![], vec![]);
    let result = files.iter().enumerate().try_for_each(|(i, (_, to))| {
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        if to.is_file() || is_link(to) {
            patiently(|| fs::rename(to, at("old", i)))?;
            saved.push(i);
        }
        patiently(|| files::move_new(&at("new", i), to))?;
        written.push(i);
        Ok(())
    });
    if result.is_err() {
        for i in written {
            let _ = fs::remove_file(&files[i].1);
        }
        let back = |i: &usize| fs::rename(at("old", *i), &files[*i].1).is_ok();
        if saved.iter().filter(|i| back(i)).count() < saved.len() {
            // What could not go back stays where it is rather than being lost.
            std::mem::forget(stage);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::addons::tests::Pages;
    use crate::ui::Script;

    fn tree(dir: &Path, files: &[(&str, &str)]) {
        for (path, content) in files {
            files::write_whole(&dir.join(path), content.as_bytes()).unwrap();
        }
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn download_marker_survives_file_folder_and_package_installs() {
        use crate::testing::marker;
        let dir = TempDir::new("marked-addons").unwrap();
        let base = Base::testing(dir.path(), Arc::new(Pages::default()));
        let turn = Turn::take(&base).unwrap();
        let source = base.root.join("source");
        fs::write(&source, "inert").unwrap();
        marker::mark(&source);
        let single = base.bin().join("plugin.asi");
        copy_file(&source, &single, false).unwrap();
        let slot = Slot::new(base.root.join("vise"));
        slot.install(&turn, |to| fs::copy(&source, to.join("mod.dll")).map(drop))
            .unwrap();
        let package = base.bin().join("package.dll");
        place_all(&base.bin(), &[(source.clone(), package.clone())]).unwrap();
        for path in [source, single, slot.live.join("mod.dll"), package] {
            marker::check(&path);
        }
    }

    #[test]
    fn a_file_that_may_not_be_written_to_is_replaced_like_any_other() {
        let dir = TempDir::new("read-only-test").unwrap();
        tree(dir.path(), &[("new", "new"), ("live", "old")]);
        let [new, live] = ["new", "live"].map(|name| dir.path().join(name));
        let protect = |on: bool| {
            let mut now = fs::metadata(&live).unwrap().permissions();
            now.set_readonly(on);
            fs::set_permissions(&live, now).unwrap();
        };
        protect(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = File::options().read(true).share_mode(1).open(&live);
            assert!(copy_file(&new, &live, true).is_err());
            assert_eq!(read(live.clone()), "old");
            assert!(fs::metadata(&live).unwrap().permissions().readonly());
            drop(held);
        }
        copy_file(&new, &live, true).unwrap();
        assert_eq!(read(live.clone()), "new");
        assert!(!fs::metadata(&live).unwrap().permissions().readonly());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_package_that_cannot_be_placed_whole_leaves_every_file_as_it_was() {
        let dir = TempDir::new("package-test").unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        tree(&from, &[("a.dll", "new a"), ("b.dll", "new b")]);
        // A folder in the way stands in for a file that is held.
        tree(&to, &[("a.dll", "old a"), ("b.dll/x", "")]);
        let files = ["a.dll", "b.dll"].map(|n| (from.join(n), to.join(n)));
        assert!(place_all(&to, &files).is_err());
        assert_eq!(read(to.join("a.dll")), "old a");
        let left: Vec<_> = files_in(&to).unwrap();
        assert_eq!(left, [Path::new("a.dll"), &Path::new("b.dll").join("x")]);

        let missing = [&files[..1], &[(from.join("c"), to.join("c"))]].concat();
        assert!(place_all(&to, &missing).is_err());
        assert_eq!(read(to.join("a.dll")), "old a");

        remove(&to.join("b.dll")).unwrap();
        place_all(&to, &files).unwrap();
        assert_eq!(read(to.join("a.dll")), "new a");
        assert_eq!(read(to.join("b.dll")), "new b");
        assert!(same_file(&files[0].0, &files[0].1), "the time is kept");
        assert_eq!(fs::read_dir(&to).unwrap().count(), 2);
    }

    #[test]
    fn a_folder_that_cannot_be_replaced_whole_stays_as_it_was() {
        let dir = TempDir::new("slot-test").unwrap();
        let slot = Slot::new(dir.path().join("in").join("x"));
        let base = Base::testing(dir.path(), Arc::new(Pages::default()));
        let turn = Turn::take(&base).unwrap();
        let fill = |text: &'static str| {
            move |to: &Path| files::write_whole(&to.join("a"), text.as_bytes())
        };
        slot.install(&turn, fill("1")).unwrap();
        let half = |to: &Path| {
            fs::write(to.join("a"), "half")?;
            Err(io::ErrorKind::StorageFull.into())
        };
        assert!(slot.install(&turn, half).is_err());
        // Its own folder is gone when it is to take its place, as when an antivirus tool holds it.
        assert!(slot.install(&turn, |to| fs::remove_dir(to)).is_err());
        assert_eq!(read(slot.live.join("a")), "1");
        assert_eq!(
            fs::read_dir(slot.live.parent().unwrap()).unwrap().count(),
            1
        );

        slot.install(&turn, fill("2")).unwrap();
        assert_eq!(
            (read(slot.live.join("a")), read(slot.old.join("a"))),
            ("2".into(), "1".into())
        );
        // Stopped between the two renamings: the old one comes back, unless it is not whole.
        fs::remove_dir_all(&slot.live).unwrap();
        drop(turn);
        let ui = Script::default();
        slot.restore(&base, &ui, |_| false).unwrap();
        assert!(!slot.live.exists());
        slot.restore(&base, &ui, |old| old.join("a").exists())
            .unwrap();
        assert_eq!(read(slot.live.join("a")), "1");
    }

    #[test]
    fn a_merge_keeps_the_players_files_and_leaves_out_what_is_named() {
        let dir = TempDir::new("merge-test").unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        tree(
            &from,
            &[
                ("a", "theirs"),
                ("s/b", "theirs"),
                ("Examples/c", ""),
                ("s/no.ini", ""),
            ],
        );
        tree(&to, &[("a", "mine!"), ("own", "mine")]);
        merge(&from, &to, false, &["examples", "NO.ini"]).unwrap();
        assert_eq!(files_in(&to).unwrap().len(), 3);
        assert_eq!(read(to.join("a")), "mine!");
        merge(&from, &to, true, &["examples", "no.ini"]).unwrap();
        assert_eq!(
            (read(to.join("a")), read(to.join("own"))),
            ("theirs".into(), "mine".into())
        );
    }

    #[test]
    fn removing_a_link_leaves_what_it_points_to() {
        let dir = TempDir::new("link-test").unwrap();
        tree(dir.path(), &[("real/x", "kept")]);
        let link = dir.path().join("link");
        crate::testing::link(&dir.path().join("real"), &link);
        remove(&link).unwrap();
        remove(&link).unwrap();
        assert_eq!(read(dir.path().join("real").join("x")), "kept");
        assert!(!is_link(&link));
    }
}
