//! What only this launcher does, and what cannot go wrong on purpose in both.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;

use crate::files::TempDir;
use crate::testing;
use crate::text::Text;
use crate::ui::{Pick, Question, Script, Stop, Ui};

use super::super::models::walk;
use super::super::optini::{self, Changes, Form};
use super::super::packages::Id;
use super::super::{Kit, action, install, opti, place, refresh, sync, under};
use super::cases::packages;
use super::ends::{moments, protect, restore, watched};

pub struct Install {
    pub dir: TempDir,
    pub kit: Kit,
}

/// An install with the packages of the tests to install from, and an older suite.
pub fn install_with_suite() -> Install {
    let dir = TempDir::new("faults").unwrap();
    let packages = packages();
    for (name, content) in &packages.files {
        fs::write(dir.path().join(name), content).unwrap();
    }
    let root = dir.path().join("jaxe");
    let kit = Kit {
        bin: root.join("bin"),
        amdnr: root.join("amdnr"),
        local: dir.path().join("local"),
        pins: packages.pins(&dir, "http://127.0.0.1:9/"),
        is_running: |_| false,
        root,
    };
    fs::create_dir_all(&kit.bin).unwrap();
    for (name, text) in [
        ("OptiScaler.dll", "old dll"),
        ("OptiScaler.ini", "old ini"),
        ("AMDNRFinalImageFlow.dll", "old flow"),
        (r"dlssnr-amd\shaders\a.spv", "old shader"),
        ("amdnr-version.txt", "0.3.5.8.30\r\n"),
        ("mine.txt", "mine"),
    ] {
        let path = under(&kit.amdnr, name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    Install { dir, kit }
}

/// All files below a folder with what is in them.
fn content(dir: &Path) -> Vec<(PathBuf, String)> {
    let read = |path: PathBuf| {
        let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
        (path, text)
    };
    walk(dir, 20).into_iter().map(read).collect()
}

/// Someone who cancels after some files, and what else happens then.
pub struct StopsAfter<F>(pub Mutex<(usize, F)>);

impl<F: FnMut() + Send> Ui for StopsAfter<F> {
    fn step(&self, _: Text, _: Option<f64>) {}
    fn ask(&self, _: Question) -> Option<usize> {
        None
    }
    fn toast(&self, _: &'static str, _: Text) {}
    fn pick(&self, _: Pick) -> Option<PathBuf> {
        None
    }
    fn cancelled(&self) -> bool {
        let (left, then) = &mut *self.0.lock().unwrap();
        if *left == 0 {
            then();
            return true;
        }
        *left -= 1;
        false
    }
}

#[test]
fn a_package_that_fails_half_way_leaves_the_old_one() {
    let Install { dir, kit } = install_with_suite();
    let archive = dir.path().join("suite.zip");
    // A folder where a file should go, among the last ones.
    let block = under(&kit.amdnr, r"dlssnr-amd\shaders\runtime\r.spv");
    fs::create_dir_all(&block).unwrap();
    fs::write(block.join("kept.txt"), "kept").unwrap();
    let before = content(&kit.root);
    let package = kit.package(Id::Suite);
    let result = install::install(&kit, &Script::default(), &package, &archive);
    assert!(matches!(result, Err(Stop::Failed(_))), "{result:?}");
    assert_eq!(content(&kit.root), before);
    assert!(package.is_newer());

    fs::remove_dir_all(&block).unwrap();
    install::install(&kit, &Script::default(), &package, &archive).unwrap();
    let after = content(&kit.root);
    let has = |name: &str, text: &str| after.contains(&(under(&kit.amdnr, name), text.into()));
    assert!(has("OptiScaler.dll", "suite dll") && has("mine.txt", "mine"));
    assert!(!package.is_newer());
    // Nothing of the work is left beside the folders of the install.
    assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 2);
}

#[test]
fn a_package_that_is_cancelled_at_any_file_leaves_the_old_one() {
    let Install { dir, kit } = install_with_suite();
    let archive = dir.path().join("suite.zip");
    let before = content(&kit.root);
    let package = kit.package(Id::Suite);
    let mut files = 0;
    loop {
        let ui = StopsAfter(Mutex::new((files, || {})));
        match install::install(&kit, &ui, &package, &archive) {
            Err(stop) => assert_eq!(stop, Stop::Cancelled),
            Ok(()) => break,
        }
        assert_eq!(content(&kit.root), before, "after {files} files");
        assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 2);
        files += 1;
    }
    assert!(files > 8, "{files}");
}

/// Windows moves nothing over a read-only file.
fn is_refused(path: &Path) -> io::Result<()> {
    match fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        true => Err(io::ErrorKind::PermissionDenied.into()),
        false => Ok(()),
    }
}

#[test]
fn a_package_that_fails_at_any_change_leaves_the_old_one_read_only_files_too() {
    let Install { dir, kit } = install_with_suite();
    let archive = dir.path().join("suite.zip");
    let package = kit.package(Id::Suite);
    let locked = kit.amdnr.join("OptiScaler.dll");
    protect(&locked);
    let before = content(&kit.root);
    for n in 0.. {
        let mut left = n;
        let fail = move |path: &Path| {
            left -= 1;
            match left {
                -1 => Err(io::Error::other("the drive is full")),
                _ => is_refused(path),
            }
        };
        let result = watched(fail, || {
            install::install(&kit, &Script::default(), &package, &archive)
        });
        assert_eq!(fs::read_dir(&kit.root).unwrap().count(), 2);
        if result.is_ok() {
            assert!(n > 15, "{n}");
            break;
        }
        assert_eq!(content(&kit.root), before, "change {n}");
        let rights = fs::metadata(&locked).unwrap().permissions();
        assert!(rights.readonly(), "change {n}");
    }
    assert_eq!(fs::read(&locked).unwrap(), b"suite dll");
}

#[test]
fn an_update_that_is_killed_at_any_moment_misses_no_file_and_comes_again() {
    for is_other_drive in [false, true] {
        let Install { dir, kit } = install_with_suite();
        let archive = dir.path().join("suite.zip");
        let package = kit.package(Id::Suite);
        let old = super::ends::files(&kit.amdnr);
        let amdnr = kit.amdnr.clone();
        // `amdnr` may be a junction to another drive, where nothing can be moved to.
        let drive = move |path: &Path| {
            let is_move = path.starts_with(&amdnr)
                && !path.to_string_lossy().ends_with(".jaxe-part")
                && !place::part_of(path).exists();
            match is_other_drive && is_move {
                true => Err(io::ErrorKind::CrossesDevices.into()),
                false => Ok(()),
            }
        };
        let (done, moments) = moments(&kit.amdnr, drive, || {
            install::install(&kit, &Script::default(), &package, &archive)
        });
        done.unwrap();
        let new = moments.last().unwrap();
        assert_eq!(new["OptiScaler.dll"], b"suite dll");
        for (i, now) in moments.iter().enumerate() {
            for (name, content) in &old {
                let is_whole = [Some(content), new.get(name)].contains(&now.get(name));
                assert!(is_whole && now.contains_key(name), "{name} at {i}");
            }
            restore(&kit.amdnr, now);
            assert_eq!(package.is_newer(), now != new, "at {i}");
        }
    }
}

#[test]
fn a_first_install_that_is_killed_does_not_pass_for_a_whole_one() {
    let Install { dir, kit } = install_with_suite();
    for (id, archive) in [
        (Id::Suite, "suite.zip"),
        (Id::Mochi, "mochi.zip"),
        (Id::Launcher, "launcher.exe"),
        (Id::Xess, "xess.zip"),
        (Id::Anr, "anr.zip"),
    ] {
        let package = kit.package(id);
        let _ = fs::remove_dir_all(&package.dir);
        fs::create_dir_all(&package.dir).unwrap();
        let ui = Script::default();
        let work = || install::install(&kit, &ui, &package, &dir.path().join(archive));
        let (done, moments) = moments(&package.dir, |_| Ok(()), work);
        done.unwrap();
        let new = moments.last().unwrap();
        assert!(moments.len() > 2);
        for now in &moments {
            restore(&package.dir, now);
            assert_eq!(kit.has(id), now == new, "{id:?}: {:?}", now.keys());
        }
    }
}

#[test]
fn what_an_install_that_was_killed_left_is_removed_by_the_next_one() {
    let Install { dir, kit } = install_with_suite();
    let write = |name: &str| {
        let path = under(&kit.root, name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    };
    write(r".nr-18c0-3f2-0\new\OptiScaler.dll");
    // One that was kept for the player, and one that jaxe.ps1 may be working in.
    write(r".nr-18c1-3f2-0\old\OptiScaler.dll");
    write(r".nr-0123456789abcdef0123456789abcdef\new\x");
    let kept = kit.root.join(".nr-18c1-3f2-0");
    crate::testing::link(&kept, &kit.root.join(".nr-1-1-1"));
    let (package, archive) = (kit.package(Id::Suite), dir.path().join("suite.zip"));
    install::install(&kit, &Script::default(), &package, &archive).unwrap();
    let has = |name: &str| kit.root.join(name).exists();
    assert!(!has(".nr-18c0-3f2-0"));
    assert!(has(".nr-18c1-3f2-0/old/OptiScaler.dll"));
    assert!(has(".nr-0123456789abcdef0123456789abcdef/new/x"));
    assert!(has(".nr-1-1-1"));
}

#[test]
fn a_file_that_cannot_be_put_back_is_kept_aside() {
    let Install { dir, kit } = install_with_suite();
    let target = kit.amdnr.join("OptiScaler.dll");
    let ui = StopsAfter(Mutex::new((8, || {
        assert_eq!(fs::read(&target).unwrap(), b"suite dll");
        fs::remove_file(&target).unwrap();
        fs::create_dir_all(target.join("in the way")).unwrap();
    })));
    let package = kit.package(Id::Suite);
    let result = install::install(&kit, &ui, &package, &dir.path().join("suite.zip"));
    assert_eq!(result, Err(Stop::Cancelled));
    let kept: Vec<_> = content(&kit.root)
        .into_iter()
        .filter(|(path, _)| path.ends_with("old/OptiScaler.dll"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].1, "old dll");
    // Not the package with it.
    let stage = kept[0].0.ancestors().nth(2).unwrap();
    assert_eq!(fs::read_dir(stage).unwrap().count(), 1);
    let ini = fs::read_to_string(kit.amdnr.join("OptiScaler.ini"));
    assert_eq!(ini.unwrap(), "old ini");
}

#[test]
fn a_changed_archive_is_not_unpacked() {
    let Install { dir, kit } = install_with_suite();
    let archive = dir.path().join("suite.zip");
    let mut bytes = fs::read(&archive).unwrap();
    bytes.push(0);
    fs::write(&archive, bytes).unwrap();
    let before = content(&kit.root);
    let package = kit.package(Id::Suite);
    let result = install::install(&kit, &Script::default(), &package, &archive);
    assert!(matches!(result, Err(Stop::Failed(_))));
    assert_eq!(content(&kit.root), before);
}

#[test]
fn a_mark_that_names_another_folder_takes_nothing_from_there() {
    let Install { dir, kit } = install_with_suite();
    fs::write(dir.path().join("jaxe/winmm.dll"), "the player's").unwrap();
    for name in [r"..\winmm.dll", "../winmm.dll", r"C:\winmm.dll", ".."] {
        opti::write(&kit, b"x", &opti::mark_of(b"x", Some(name), "")).unwrap();
        opti::set(&kit, &Script::default(), None).unwrap();
        assert!(kit.root.join("winmm.dll").exists(), "{name}");
        // The rest is a launcher's own and goes.
        assert_eq!(fs::read_dir(&kit.bin).unwrap().count(), 0, "{name}");
    }
}

#[test]
fn an_ini_without_its_mark_does_not_stay_behind_as_the_players() {
    let Install { dir: _dir, kit } = install_with_suite();
    fs::create_dir(kit.opti_mark()).unwrap();
    let written = opti::write(&kit, b"x", &opti::mark_of(b"x", None, ""));
    assert!(written.is_err());
    assert!(!kit.opti_ini().exists());
    fs::remove_dir(kit.opti_mark()).unwrap();
    assert!(!kit.has_own_opti());
}

#[test]
fn letters_that_are_not_ascii_stay_in_an_ini() {
    let Install { dir: _dir, kit } = install_with_suite();
    let bytes = b"\xEF\xBB\xBF[Menu]\n; f\xFCr \xE2\x82\xAC\nShortcutKey=auto\n";
    fs::write(kit.opti_ini(), bytes).unwrap();
    let mut changes = Changes::default();
    changes.set("menu", "shortcutkey", "0x24");
    let text = optini::read(&kit.opti_ini()).unwrap();
    let lines = optini::rewrite(&text, &changes, Form::Tight);
    let wanted = b"[Menu]\r\n; f\xFCr \xE2\x82\xAC\r\nShortcutKey=0x24\r\n\r\n";
    assert_eq!(optini::bytes(&lines), wanted);
}

#[test]
fn stopping_while_files_are_compared_ends_it_and_the_next_start_goes_on() {
    let Install { dir: _dir, kit } = install_with_suite();
    let stopped = sync::run(&kit.amdnr, &kit.bin, &|| true, &|| Ok(()));
    assert_eq!(stopped, Err(Stop::Cancelled));
    assert!(!kit.amdnr.join(sync::CACHE).exists());
    let done = sync::run(&kit.amdnr, &kit.bin, &|| false, &|| Ok(()));
    assert_eq!(done, Ok(vec![]));
    let shader = under(&kit.bin, r"dlssnr-amd\shaders\a.spv");
    assert_eq!(fs::read(shader).unwrap(), b"old shader");
}

#[test]
fn the_window_hears_what_is_installed_and_can_only_name_known_packages() {
    let test = testing::ctx("neural-fact");
    let suite = test.file("jaxe/amdnr/OptiScaler.dll", "x");
    test.file("jaxe/amdnr/OptiScaler.ini", "x");
    test.file("jaxe/amdnr/amdnr-version.txt", "0.3.5.8.31\r\nX\r\n");
    refresh(&test.ctx);
    let told = || {
        let events = test.events();
        let (_, fact) = events.iter().rfind(|(name, _)| name == "fact").unwrap();
        assert_eq!(fact["name"], "neural");
        fact["value"].clone()
    };
    let known = json!({ "installed": true, "version": "0.3.5.8.31", "newest": "0.3.5.8.32" });
    assert_eq!(told()["suite"], known);
    assert_eq!(told()["mochi"]["installed"], false);
    fs::remove_file(suite).unwrap();
    action(&test.ctx, "look", json!(null)).unwrap();
    assert_eq!(told()["suite"]["installed"], false);

    for id in [json!({ "id": r"..\x" }), json!({}), json!("suite")] {
        assert!(action(&test.ctx, "install", id).is_err());
    }
    assert!(action(&test.ctx, "nothing", json!(null)).is_err());
}

#[cfg(windows)]
#[test]
fn download_marker_survives_neural_launcher_install() {
    use crate::testing::marker;
    let Install { dir, kit } = install_with_suite();
    let archive = dir.path().join("launcher.exe");
    marker::mark(&archive);
    install::install(
        &kit,
        &Script::default(),
        &kit.package(Id::Launcher),
        &archive,
    )
    .unwrap();
    marker::check(&archive);
    marker::check(&kit.amdnr.join("AMDNR-Launcher.exe"));
}
