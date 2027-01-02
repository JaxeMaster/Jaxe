use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::testing::{self, Test};

type Tree = BTreeMap<String, String>;

const INSTALL: &[(&str, &str)] = &[
    ("jaxe.ps1", "old launcher"),
    ("jaxe Launcher.cmd", "old shortcut"),
    ("version.txt", "1.0.0"),
    ("only-in-old.md", "stays"),
    ("bin/jaxe.exe", "old engine"),
    ("bin/bindings.ini", "the player's keys"),
    ("bin/shader-replace/a.dxil", "old a"),
    ("bin/shader-replace/sub/b.dxil", "old b"),
    // The player's.
    ("jaxe.ini", "Theme=Red\r\n"),
    ("profiles.json", "{}"),
    ("mods/own/mod.txt", "mine"),
    ("bin/tweak.dll", "mine as well"),
];
const RELEASE: &[(&str, &str)] = &[
    ("jaxe.ps1", "new launcher"),
    ("jaxe Launcher.cmd", "new shortcut"),
    ("version.txt", "0.9 of the build before"),
    ("bin/jaxe.exe", "new engine"),
    ("bin/bindings.ini", "default keys"),
    ("bin/new/deep/c.bin", "new c"),
    ("bin/shader-replace/a.dxil", "new a"),
    ("bin/shader-replace/sub/b.dxil", "new b"),
    ("bin/shader-replace/sub/d.dxil", "new d"),
    ("JAXE.INI", "Theme=Gold\r\n"),
    ("mods/own/mod.txt", "not mine"),
    ("mods/readme.txt", "no"),
];
/// One for each file that is copied, one for each that is put in place.
const STEPS: usize = 11;
/// Something must be left to start at any time, and this launcher can have any name.
const NEVER_MISSING: [&str; 4] = [
    "jaxe.ps1",
    "jaxe Launcher.cmd",
    "bin/jaxe.exe",
    "version.txt",
];

fn put_files(dir: &Path, files: &[(&str, &str)]) {
    let _ = fs::remove_dir_all(dir);
    for (path, content) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

/// Every file with its content, without what the update itself keeps there.
fn tree(root: &Path) -> Tree {
    let mut paths = files_in(root).unwrap();
    paths.retain(|path| !path.starts_with(".jaxe-update/"));
    let read = |path: String| (path.clone(), fs::read_to_string(root.join(path)).unwrap());
    paths.into_iter().map(read).collect()
}

fn updated() -> Tree {
    let mut tree: Tree = INSTALL
        .iter()
        .map(|(path, content)| ((*path).to_owned(), (*content).to_owned()))
        .collect();
    let theirs = ["JAXE.INI", "bin/bindings.ini"];
    for (path, content) in RELEASE {
        if !theirs.contains(path) && !path.starts_with("mods/") {
            tree.insert((*path).to_owned(), (*content).to_owned());
        }
    }
    tree.insert("version.txt".to_owned(), "2.0.0".to_owned());
    tree
}

/// Panics when it is called once more than this.
fn killer(step: usize) -> impl Fn() {
    let left = Cell::new(step);
    move || {
        assert!(left.get() > 0, "killed");
        left.set(left.get() - 1);
    }
}

/// While this lives, this file cannot be replaced. Outside Windows nothing in its folder can.
pub struct Locked {
    #[cfg(windows)]
    _file: File,
    #[cfg(unix)]
    folder: PathBuf,
}

impl Locked {
    pub fn new(file: PathBuf) -> Self {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = File::options().read(true).share_mode(0).open(file).unwrap();
            Self { _file: file }
        }
        #[cfg(unix)]
        {
            let folder = file.parent().unwrap().to_owned();
            set_access(&folder, 0o555);
            Self { folder }
        }
    }
}

#[cfg(unix)]
fn set_access(folder: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        set_access(&self.folder, 0o755);
    }
}

struct Case {
    test: Test,
    root: PathBuf,
}

impl Case {
    fn new(name: &str) -> Self {
        let test = testing::ctx(name);
        let root = test.ctx.install.root.clone();
        put_files(&root, INSTALL);
        Self { test, root }
    }

    fn unpacked(&self) -> PathBuf {
        let source = prepare(&self.root).unwrap().join("jaxe");
        put_files(&source, RELEASE);
        source
    }

    fn update(&self, before: &dyn Fn() -> Done, restart: &dyn Fn() -> Done) -> Done {
        replace(&self.root, &self.unpacked(), "2.0.0", before, restart)
    }

    /// Ends the update without another word at the step with this number, as when the PC loses power. `None` when the
    /// update has no such step.
    fn killed_at(&self, step: usize) -> Option<()> {
        put_files(&self.root, INSTALL);
        let kill = killer(step);
        let kill = || {
            kill();
            Ok(())
        };
        let update = || self.update(&kill, &kill).unwrap();
        let killed = catch_unwind(AssertUnwindSafe(update)).err().map(drop);
        self.nothing_is_missing();
        killed
    }

    /// The same for taking an update back.
    fn undo_killed_at(&self, step: usize) -> Option<()> {
        let kill = killer(step);
        let undo = || settle_with(&self.root, &kill).unwrap();
        let killed = catch_unwind(AssertUnwindSafe(undo)).err().map(drop);
        self.nothing_is_missing();
        killed
    }

    fn nothing_is_missing(&self) {
        for path in NEVER_MISSING {
            assert!(self.root.join(path).is_file(), "{path} is missing");
        }
    }

    fn lines(&self, stop: Done) -> String {
        match stop.unwrap_err() {
            Stop::Failed(lines) => {
                let lines: Vec<_> = lines.iter().map(Text::english).collect();
                lines.join("\n")
            }
            Stop::Cancelled => "cancelled".to_owned(),
        }
    }
}

#[test]
fn an_update_replaces_the_releases_files_and_keeps_the_players() {
    let case = Case::new("swap-ok");
    case.update(&|| Ok(()), &|| Ok(())).unwrap();
    assert_eq!(tree(&case.root), updated());
    assert!(!is_unsettled(&case.root));
}

#[test]
fn a_failure_at_any_step_puts_everything_back() {
    let case = Case::new("swap-fail");
    let before = tree(&case.root);
    for step in 0usize.. {
        let left = Cell::new(step);
        let fail = || match left.replace(left.get().wrapping_sub(1)) {
            0 => Err(io::Error::from(io::ErrorKind::StorageFull).into()),
            _ => Ok(()),
        };
        let result = case.update(&fail, &|| Ok(()));
        if result.is_ok() {
            assert_eq!(step, STEPS);
            break;
        }
        let told = case.lines(result);
        assert!(
            told.starts_with("The previous version was restored. ["),
            "{told}"
        );
        assert_eq!(tree(&case.root), before, "step {step}");
        assert!(!is_unsettled(&case.root));
    }
    assert_eq!(tree(&case.root), updated());
}

#[test]
fn a_launcher_that_does_not_start_or_a_cancel_puts_everything_back() {
    let case = Case::new("swap-restart");
    let before = tree(&case.root);
    let age = || {
        let file = fs::metadata(case.root.join("bin/jaxe.exe")).unwrap();
        file.modified().unwrap()
    };
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
    let file = File::options()
        .write(true)
        .open(case.root.join("bin/jaxe.exe"));
    file.unwrap().set_modified(old).unwrap();
    let result = case.update(&|| Ok(()), &|| Err(text!("updates.noWindow").into()));
    assert_eq!(age(), old);
    assert_eq!(
        case.lines(result),
        "The previous version was restored. [launcher restart] The updated launcher did not display its window."
    );
    assert_eq!(tree(&case.root), before);
    for cancelled in [
        case.update(&|| Err(Stop::Cancelled), &|| Ok(())),
        case.update(&|| Ok(()), &|| Err(Stop::Cancelled)),
    ] {
        assert_eq!(cancelled, Err(Stop::Cancelled));
        assert_eq!(tree(&case.root), before);
    }
}

#[test]
fn an_update_killed_at_any_step_is_taken_back_or_complete_at_the_next_start() {
    let case = Case::new("swap-kill");
    let before = tree(&case.root);
    let mut taken_back = 0;
    for step in 0usize.. {
        if case.killed_at(step).is_none() {
            break;
        }
        // Half of a copy, as when the power goes while it is written.
        case.test
            .file("jaxe/.jaxe-update/old/bin/.7-7.tmp", "old eng");
        let undone = settle(&case.root).unwrap();
        // The last step is the restart: every file is in place then.
        let expected = if undone { &before } else { &updated() };
        assert_eq!(&tree(&case.root), expected, "step {step}");
        assert!(!is_unsettled(&case.root));
        assert!(!settle(&case.root).unwrap());
        taken_back += usize::from(undone);
    }
    assert_eq!(taken_back, STEPS);
}

#[test]
fn taking_back_can_itself_be_killed_at_any_step() {
    let case = Case::new("swap-kill-undo");
    let before = tree(&case.root);
    for step in (0..STEPS).step_by(2) {
        for undo_step in 0usize.. {
            case.killed_at(step).unwrap();
            let killed = case.undo_killed_at(undo_step);
            settle(&case.root).unwrap();
            assert_eq!(tree(&case.root), before, "{step}/{undo_step}");
            assert!(!is_unsettled(&case.root));
            if killed.is_none() {
                break;
            }
        }
    }
}

#[test]
fn a_damaged_journal_is_no_dead_end() {
    let case = Case::new("swap-damaged");
    let list = Work::at(&case.root).journal();
    // Not known as an addition of the update any more, and harmless.
    let without_added = |mut tree: Tree| {
        tree.remove("bin/new/deep/c.bin");
        tree
    };
    let before = tree(&case.root);
    for step in 0..=STEPS {
        for part in 0..3 {
            case.killed_at(step).unwrap();
            let bytes = fs::read(&list).unwrap();
            fs::write(&list, &bytes[..bytes.len() * part / 3]).unwrap();
            // The first try does not get far either.
            case.undo_killed_at(2);
            settle(&case.root).unwrap();
            let expected = match step {
                STEPS => without_added(updated()),
                _ => before.clone(),
            };
            let now = without_added(tree(&case.root));
            assert_eq!(now, expected, "step {step}, part {part}");
            assert!(!is_unsettled(&case.root));
        }
    }
    case.update(&|| Ok(()), &|| Ok(())).unwrap();
    assert_eq!(tree(&case.root), updated());
}

/// Written into the file that is there, a full drive or a crash would leave half a journal. A second name of that file
/// shows it.
#[test]
fn the_journal_is_written_in_one_step() {
    let case = Case::new("swap-journal");
    let source = case.unpacked();
    let other = case.test.file("other.txt", "as before");
    fs::hard_link(&other, Work::at(&case.root).journal()).unwrap();
    replace(&case.root, &source, "2.0.0", &|| Ok(()), &|| Ok(())).unwrap();
    assert_eq!(fs::read(other).unwrap(), b"as before");
}

#[test]
fn a_version_installed_over_half_an_update_is_not_mixed_with_the_old_one() {
    let case = Case::new("swap-other");
    // By hand it can also be the version of the update.
    for number in ["3.0.0", "2.0.0"] {
        for undo_step in [None, Some(0), Some(1), Some(3)] {
            for is_damaged in [false, true] {
                case.killed_at(8).unwrap();
                if is_damaged {
                    fs::write(Work::at(&case.root).journal(), "{").unwrap();
                }
                if let Some(step) = undo_step {
                    case.undo_killed_at(step).unwrap();
                } else if is_damaged {
                    continue;
                }
                for path in NEVER_MISSING {
                    fs::write(case.root.join(path), "installed since").unwrap();
                }
                fs::write(case.root.join(VERSION), number).unwrap();
                let now = tree(&case.root);
                assert!(!settle(&case.root).unwrap());
                assert_eq!(tree(&case.root), now, "{number} {undo_step:?}");
                assert!(!is_unsettled(&case.root));
            }
        }
    }
}

#[test]
fn a_locked_file_leaves_the_old_version() {
    let case = Case::new("swap-locked");
    let source = case.unpacked();
    for dir in [&case.root, &source] {
        fs::create_dir_all(dir.join("bin/locked")).unwrap();
        fs::write(dir.join("bin/locked/x.dll"), "x").unwrap();
    }
    let before = tree(&case.root);
    let lock = Locked::new(case.root.join("bin/locked/x.dll"));
    let result = replace(&case.root, &source, "2.0.0", &|| Ok(()), &|| Ok(()));
    drop(lock);
    let told = case.lines(result);
    let start = r"The previous version was restored. [bin\locked\x.dll] ";
    assert!(told.starts_with(start), "{told}");
    assert_eq!(tree(&case.root), before);
}

#[test]
fn what_cannot_be_put_back_now_is_at_the_next_start() {
    let case = Case::new("swap-stuck");
    let before = tree(&case.root);
    // The file in the install, or the copy of the old one.
    for folder in ["", ".jaxe-update/old/"] {
        let lock = RefCell::new(None);
        let result = case.update(&|| Ok(()), &|| {
            let file = case.root.join(format!("{folder}bin/jaxe.exe"));
            lock.replace(Some(Locked::new(file)));
            Err(text!("updates.exited").into())
        });
        case.nothing_is_missing();
        assert!(case.root.join("bin/shader-replace/a.dxil").is_file());
        let told = case.lines(result);
        assert!(
            told.starts_with("Restore incomplete. Previous files are in "),
            "{told}"
        );
        assert!(
            told.ends_with("[launcher restart] The updated launcher exited during startup."),
            "{told}"
        );
        discard(&case.root);
        for result in [
            settle(&case.root).map(drop),
            // Another update would lose the old files.
            prepare(&case.root).map(drop),
        ] {
            let told = case.lines(result);
            let start = "The last update was interrupted, and its files could not be put back: ";
            assert!(told.starts_with(start), "{told}");
            assert!(told.contains("unpack it over the jaxe folder"), "{told}");
        }
        case.nothing_is_missing();
        drop(lock);
        assert!(settle(&case.root).unwrap());
        assert_eq!(tree(&case.root), before);
    }
}

#[test]
fn a_file_stays_when_the_other_cannot_take_its_place() {
    let case = Case::new("swap-exchange");
    let bin = case.root.join("bin");
    let file = bin.join("jaxe.exe");
    // A folder can be moved, but not into itself.
    let result = Work::at(&case.root).exchange(&bin, &file);
    assert!(result.is_err());
    assert_eq!(fs::read(file).unwrap(), b"old engine");
}

/// Windows does not let a program that runs be replaced or deleted, only moved.
#[cfg(windows)]
#[test]
fn a_program_that_runs_is_replaced_and_taken_back() {
    use std::process::{Command, Stdio};
    let case = Case::new("swap-running");
    let program = case.root.join("running.exe");
    let source = case.unpacked();
    fs::write(source.join("running.exe"), "new program").unwrap();
    let shell = Path::new(&std::env::var("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    let shell = fs::read(shell).unwrap();
    fs::write(&program, &shell).unwrap();
    // Waits for its input.
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(&program)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let result = replace(&case.root, &source, "2.0.0", &|| Ok(()), &|| {
        assert_eq!(fs::read(&program).unwrap(), b"new program");
        Err(text!("updates.exited").into())
    });
    assert!(case.lines(result).starts_with("The previous version was"));
    assert!(fs::read(&program).unwrap() == shell);
    child.kill().unwrap();
    child.wait().unwrap();
    settle(&case.root).unwrap();
    case.update(&|| Ok(()), &|| Ok(())).unwrap();
    assert!(!is_unsettled(&case.root));
}

#[test]
fn the_players_own_shaders_are_kept_beside_the_engines() {
    let case = Case::new("swap-shaders");
    let own = "bin/shader-replace/own.dxil";
    fs::write(case.root.join(own), "mine").unwrap();
    let before = tree(&case.root);
    // Without a place for them, the update is taken back.
    let backups = case.root.join("backups");
    fs::write(&backups, "in the way").unwrap();
    let told = case.lines(case.update(&|| Ok(()), &|| Ok(())));
    let start = r"The previous version was restored. [bin\shader-replace] ";
    assert!(told.starts_with(start), "{told}");
    fs::remove_file(&backups).unwrap();
    assert_eq!(tree(&case.root), before);
    // Nor do copies stay of an update that is taken back later.
    let result = case.update(&|| Ok(()), &|| Err(text!("updates.exited").into()));
    assert!(result.is_err());
    assert_eq!(tree(&case.root), before);

    case.update(&|| Ok(()), &|| Ok(())).unwrap();
    assert!(!case.root.join(own).exists());
    let tree = tree(&case.root);
    let mut kept = tree
        .keys()
        .filter(|path| path.starts_with("backups/shaders-"));
    assert_eq!(kept.clone().count(), 3);
    assert!(kept.any(|path| path.ends_with("/own.dxil")));
}

#[test]
fn a_package_that_is_not_a_launcher_changes_nothing() {
    let case = Case::new("swap-bad");
    let before = tree(&case.root);
    let without = |path: &str| {
        let source = case.unpacked();
        fs::remove_file(source.join(path)).unwrap();
        case.lines(replace(
            &case.root,
            &source,
            "2.0.0",
            &|| Ok(()),
            &|| Ok(()),
        ))
    };
    assert_eq!(without("jaxe.ps1"), "The package is missing jaxe.ps1.");
    assert_eq!(
        without("bin/jaxe.exe"),
        r"The package is missing bin\jaxe.exe."
    );
    assert_eq!(
        without("jaxe Launcher.cmd"),
        "The package is missing jaxe Launcher.cmd."
    );
    let source = case.unpacked();
    let result = replace(&case.root, &source, "2.0.0; rm", &|| Ok(()), &|| Ok(()));
    assert_eq!(case.lines(result), "Invalid release version.");
    settle(&case.root).unwrap();
    assert_eq!(tree(&case.root), before);

    fs::create_dir_all(case.root.join("bin/new/deep/c.bin")).unwrap();
    let result = case.update(&|| Ok(()), &|| Ok(()));
    assert_eq!(
        case.lines(result),
        r"A directory is in the way of bin\new\deep\c.bin."
    );
    assert_eq!(tree(&case.root), before);
}

#[test]
fn a_changed_journal_reaches_nothing_of_the_players_and_nothing_outside() {
    let case = Case::new("swap-hostile");
    let outside = case.test.file("outside.txt", "not the launcher's");
    case.test.file("jaxe/data/save.bin", "mine");
    let before = tree(&case.root);
    let absolute = outside.display().to_string();
    for path in [
        "../outside.txt",
        "bin/../../outside.txt",
        &absolute,
        r"C:\x",
        "",
        "bin",
        "bin/",
        "bin/bindings.ini",
        r"bin\bindings.ini",
        "jaxe.ini",
        "JAXE.INI",
        "jaxe.ini/",
        "mods",
        "Mods/own/mod.txt",
        "data",
        "data/save.bin",
    ] {
        let dir = prepare(&case.root).unwrap();
        fs::create_dir(dir.with_file_name("new")).unwrap();
        for own in ["jaxe.ini", "mods/own/mod.txt", "data/save.bin", BINDINGS] {
            case.test
                .file(&format!("jaxe/.jaxe-update/old/{own}"), "not mine");
        }
        let journal = Journal {
            was: Some("1.0.0".to_owned()),
            added: vec![path.to_owned()],
        };
        Work::at(&case.root).write(&journal).unwrap();
        assert!(settle(&case.root).unwrap());
        assert_eq!(tree(&case.root), before, "{path}");
        assert_eq!(fs::read(&outside).unwrap(), b"not the launcher's");
    }
}

#[test]
fn one_launcher_at_a_time_changes_the_files() {
    let case = Case::new("swap-lock");
    let lock = Lock::take(&case.root).unwrap();
    assert!(Lock::take(&case.root).is_err());
    drop(lock);
    assert!(Lock::take(&case.root).is_ok());
    assert!(!case.root.join(LOCK).exists());
}

#[test]
fn swap_checks_missing_and_non_directory_parents_before_writing() {
    let case = Case::new("swap-parents");
    let work = Work::at(&case.root);
    assert!(work.destinations("bin/new/file").is_ok());
    assert!(work.destinations("bin/jaxe.exe/file").is_err());
    assert!(work.destinations("../outside").is_err());
    assert!(work.destinations("missing/../file").is_err());
    assert_eq!(
        fs::read(case.root.join("bin/jaxe.exe")).unwrap(),
        b"old engine"
    );
}

#[cfg(unix)]
#[test]
fn redirected_destinations_block_install_and_recovery_without_losing_the_journal() {
    use std::os::unix::fs::symlink;
    let case = Case::new("swap-redirect");
    let sentinel = case.test.file("other/deep/c.bin", "unchanged");
    let link = case.root.join("bin/new");
    symlink(case.test.dir().join("other"), &link).unwrap();
    let result = case.update(&|| Ok(()), &|| Ok(()));
    assert!(result.is_err());
    let work = Work::at(&case.root);
    assert!(!work.journal().exists());
    discard(&case.root);
    work.write(&Journal {
        was: Some("1.0.0".to_owned()),
        added: vec!["bin/new/deep/c.bin".to_owned()],
    })
    .unwrap();
    assert!(settle(&case.root).is_err());
    assert!(work.journal().is_file());
    assert_eq!(fs::read(&sentinel).unwrap(), b"unchanged");
    fs::remove_file(link).unwrap();
    assert!(settle(&case.root).unwrap());
    assert_eq!(fs::read(sentinel).unwrap(), b"unchanged");
}

#[cfg(windows)]
#[test]
fn writing_and_recovery_pin_the_whole_parent_chain() {
    let case = Case::new("swap-hold");
    let file = case.root.join("bin/data/en/launcher.txt");
    write_checked(&case.root, &file, b"settings").unwrap();
    let chain = guard::parents(&case.root, &file, false).unwrap();
    for parent in ["bin", "bin/data", "bin/data/en"] {
        let dir = case.root.join(parent);
        let moved = dir.with_extension("moved");
        let err = fs::rename(&dir, &moved).unwrap_err();
        assert!(matches!(err.raw_os_error(), Some(5 | 32)));
        assert_eq!(fs::read(&file).unwrap(), b"settings");
    }
    drop(chain);
    fs::rename(case.root.join("bin"), case.root.join("restored")).unwrap();
    assert_eq!(
        fs::read(case.root.join("restored/data/en/launcher.txt")).unwrap(),
        b"settings"
    );
}

#[test]
fn a_new_journal_after_discard_keeps_old_settings_untouched() {
    let case = Case::new("swap-write");
    let work = Work::at(&case.root);
    discard(&case.root);
    let before = tree(&case.root);
    work.write(&Journal {
        was: Some("1.0.0".to_owned()),
        added: Vec::new(),
    })
    .unwrap();
    assert!(work.journal().is_file());
    assert!(settle(&case.root).unwrap());
    assert_eq!(tree(&case.root), before);
}
