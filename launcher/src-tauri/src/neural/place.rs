//! Files put beside the engine, which another program, the game itself or an injected tool may have open.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use crate::files;
use crate::text;
use crate::ui::{Done, Kind, Question, Stop, Ui};

use super::users;

/// ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION. Files elsewhere than on Windows never fail with these.
fn is_shared(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(32 | 33))
}

/// Runs ahead of each change to a file. The tests end the work here: a full drive, or a launcher that is killed.
#[cfg(not(test))]
pub fn before(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub use super::tests::ends::before;

/// The unfinished copy of a file.
pub fn part_of(file: &Path) -> PathBuf {
    let mut name = OsString::from(file);
    name.push(".jaxe-part");
    name.into()
}

/// Takes the read-only mark off a file, which nothing could be moved over.
pub fn unlock(file: &Path) -> io::Result<()> {
    let mut rights = fs::metadata(file)?.permissions();
    if !rights.readonly() {
        return Ok(());
    }
    #[allow(clippy::permissions_set_readonly_false)]
    rights.set_readonly(false);
    fs::set_permissions(file, rights)
}

/// `Copy-Item -Force`, but the old file stays until the new one is complete. The copy has the original's time, by which
/// the next launch sees that both are the same.
pub fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if File::open(to).is_ok() {
        unlock(to)?;
        // Moving a file over a loaded DLL is refused as "access denied". Opening it says what is really wrong.
        OpenOptions::new().write(true).open(to)?;
    }
    whole(to, |part| fill(part, from))
}

fn fill(part: &Path, from: &Path) -> io::Result<()> {
    fs::copy(from, part)?;
    unlock(part)?;
    set_time(part, from)
}

/// Makes a file under another name first. A launcher that is killed leaves that one, which `clean` in `opti.rs` or the
/// next copy takes away.
fn unfinished(to: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    let part = part_of(to);
    remove(&part)?;
    before(&part)
        .and_then(|()| make(&part))
        .inspect_err(|_| _ = fs::remove_file(&part))?;
    Ok(part)
}

fn whole(to: &Path, make: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let part = unfinished(to, make)?;
    rename(&part, to).inspect_err(|_| _ = fs::remove_file(&part))
}

/// Writes a file in one step.
pub fn write(to: &Path, content: &[u8]) -> io::Result<()> {
    whole(to, |part| {
        let mut file = File::create(part)?;
        file.write_all(content)?;
        file.sync_all()
    })
}

pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    before(to)?;
    files::patiently(|| fs::rename(from, to))
}

/// `Copy-Item -Recurse -Force`.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let source = entry?.path();
        let target = to.join(source.file_name().unwrap_or_default());
        match source.is_dir() {
            true => copy_tree(&source, &target)?,
            false => copy(&source, &target)?,
        }
    }
    Ok(())
}

/// Gives a file the time of another.
pub fn set_time(file: &Path, like: &Path) -> io::Result<()> {
    let time = fs::metadata(like)?.modified()?;
    OpenOptions::new()
        .write(true)
        .open(file)?
        .set_modified(time)
}

/// `Remove-Item -Force` of a file or a link. One that is not there is fine.
pub fn remove(path: &Path) -> io::Result<()> {
    let Ok(data) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !data.is_symlink() {
        unlock(path)?;
    }
    before(path)?;
    fs::remove_file(path)
}

/// The SHA-256 of a file.
pub fn hash(ui: &dyn Ui, path: &Path) -> Done<String> {
    let mut hash = String::new();
    patiently(ui, path, None, || {
        hash = files::sha256(path)?;
        Ok(())
    })?;
    Ok(hash)
}

/// `Update-OptiFile`: `source` at `path`. An identical file stays, for a loaded DLL can be read but not replaced.
/// `first` runs ahead of a change.
pub fn update(
    ui: &dyn Ui,
    path: &Path,
    source: &Path,
    sync_time: bool,
    first: &dyn Fn() -> Done,
) -> Done {
    let mut is_same = false;
    patiently(ui, path, Some(source), || {
        is_same = path.is_file() && files::sha256(path)? == files::sha256(source)?;
        Ok(())
    })?;
    if !is_same {
        first()?;
        return patiently(ui, path, Some(source), || copy(source, path));
    }
    if sync_time {
        // Without this the next launch would have to compare the content again.
        let _ = set_time(path, source);
    }
    Ok(())
}

/// A complete copy of `source` beside `path`, for `put_new`.
pub fn stage(ui: &dyn Ui, path: &Path, source: &Path) -> Done<PathBuf> {
    patiently(ui, path, Some(source), || {
        unfinished(path, |part| fill(part, source)).map(drop)
    })?;
    Ok(part_of(path))
}

/// Moves a file to a name that nothing has. `false` when something does.
pub fn put_new(ui: &dyn Ui, path: &Path, file: &Path) -> Done<bool> {
    let mut is_new = true;
    patiently(ui, path, Some(file), || {
        before(path)?;
        match files::patiently(|| files::move_new(file, path)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => is_new = false,
            result => result?,
        }
        Ok(())
    })?;
    Ok(is_new)
}

/// `Update-OptiFile` without a source: the file goes.
pub fn take(ui: &dyn Ui, path: &Path) -> Done {
    patiently(ui, path, None, || remove(path))
}

/// Tries again for a moment, then lets the player close what uses the file.
fn patiently(
    ui: &dyn Ui,
    path: &Path,
    source: Option<&Path>,
    mut act: impl FnMut() -> io::Result<()>,
) -> Done {
    let mut tries = 0;
    loop {
        match act() {
            Ok(()) => return Ok(()),
            Err(e) if !is_shared(&e) => return Err(e.into()),
            Err(_) if tries < 3 => {
                tries += 1;
                sleep(Duration::from_millis(200));
                ui.check()?;
                continue;
            }
            Err(_) => tries = 0,
        }
        let locked = |file: &&Path| File::open(file).is_err_and(|e| is_shared(&e));
        let busy = source.filter(locked).unwrap_or(path);
        let mut lines = vec![text!("neural.busy", &busy.display())];
        let users = users::of(busy);
        if !users.is_empty() {
            lines.push(text!("neural.busyBy", &users.join(", ")));
        }
        lines.push(text!("neural.busyRetry"));
        let question = Question {
            kind: Kind::Warning,
            lines,
            buttons: vec![text!("ui.btn.Retry"), text!("ui.btn.Cancel")],
        };
        if ui.ask(question) != Some(0) {
            return Err(Stop::Cancelled);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TempDir;
    use crate::text::Text;
    use crate::ui::{Pick, Script};

    /// `-NoGui`, which asks in a box of its own.
    struct NoWindow(Script);

    impl Ui for NoWindow {
        fn step(&self, _: Text, _: Option<f64>) {}
        fn ask(&self, question: Question) -> Option<usize> {
            self.0.ask(question)
        }
        fn toast(&self, _: &'static str, _: Text) {}
        fn pick(&self, _: Pick) -> Option<PathBuf> {
            None
        }
        fn cancelled(&self) -> bool {
            false
        }
        fn is_console(&self) -> bool {
            true
        }
    }

    fn busy() -> io::Error {
        io::Error::from_raw_os_error(32)
    }

    #[test]
    fn a_file_in_use_is_tried_again_and_then_the_player_is_asked() {
        let path = Path::new("bin/winmm.dll");
        let free_after = |mut tries: i32| {
            move || {
                tries -= 1;
                if tries == 0 { Ok(()) } else { Err(busy()) }
            }
        };
        let ui = Script::answering(&[Some(0)]);
        patiently(&ui, path, None, free_after(5)).unwrap();
        let question = "OptiScaler setup paused because a file is in use.\n\nbin/winmm.dll\n\
            Close the app using the file, then choose Retry. Cancel stops this launch.";
        assert_eq!(ui.told(), [question]);
        let ui = NoWindow(Script::answering(&[Some(0), Some(1)]));
        patiently(&ui, path, None, free_after(5)).unwrap();
        let cancelled = patiently(&ui, path, None, free_after(5));
        assert_eq!(cancelled, Err(Stop::Cancelled));
        assert_eq!(ui.0.told(), [question, question]);
        let ui = Script::answering(&[None]);
        let cancelled = patiently(&ui, path, None, || Err(busy()));
        assert_eq!(cancelled, Err(Stop::Cancelled));
    }

    #[test]
    fn another_error_is_told_at_once() {
        let ui = Script::default();
        let full = || Err(io::Error::other("the drive is full"));
        let result = patiently(&ui, Path::new("x"), None, full);
        assert!(matches!(result, Err(Stop::Failed(_))));
        assert!(ui.told().is_empty());
    }

    #[test]
    fn an_identical_file_stays_and_a_changed_or_locked_one_is_replaced_whole() {
        let dir = TempDir::new("place").unwrap();
        let (from, to) = (dir.path().join("a.dll"), dir.path().join("b.dll"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "new").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let before = fs::metadata(&to).unwrap().modified().unwrap();
        let never = || panic!("nothing changes");
        update(&Script::default(), &to, &from, false, &never).unwrap();
        assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), before);
        update(&Script::default(), &to, &from, true, &never).unwrap();
        assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), old);

        fs::write(&to, "old").unwrap();
        let mut rights = fs::metadata(&to).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(&to, rights).unwrap();
        let refused = update(&Script::default(), &to, &from, false, &|| {
            Err(Stop::Cancelled)
        });
        assert_eq!(refused, Err(Stop::Cancelled));
        assert_eq!(fs::read(&to).unwrap(), b"old");
        update(&Script::default(), &to, &from, false, &|| Ok(())).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(fs::metadata(&to).unwrap().modified().unwrap(), old);
        let none = dir.path().join("none");
        assert!(update(&Script::default(), &to, &none, false, &|| Ok(())).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"new");
        take(&Script::default(), &to).unwrap();
        take(&Script::default(), &to).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
