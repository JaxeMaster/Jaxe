//! Two launchers of one install at the same time, and what one that was stopped half way leaves.

use std::sync::Barrier;
use std::thread;

use super::super::pins::pins;
use super::super::turn::Turn;
use super::super::{catalog, clean_up, kerosene, radio, sixm, vise_files};
use super::faults::{offer_mod, update_mod};
use super::*;
use crate::testing;
use crate::ui::{Script, Stop};

/// What two launchers get when they do the same at once, each with a session of its own.
fn both<T: Send>(place: &Place, act: impl Fn(&Base, &Script) -> T + Sync) -> [T; 2] {
    let (bases, start) = ([place.base(), place.base()], Barrier::new(2));
    let one = |base: &Base| {
        start.wait();
        act(base, &Script::default())
    };
    thread::scope(|threads| {
        let other = threads.spawn(|| one(&bases[1]));
        [one(&bases[0]), other.join().unwrap()]
    })
}

/// The folder as it was, without waiting for the drive at every file.
fn reset(root: &Path, files: Files) {
    let _ = fs::remove_dir_all(root);
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        age(&path, 10);
    }
}

/// Runs it often, as not every round goes wrong, and says how many did.
fn rounds(place: &Place, files: Files, round: impl Fn() -> Result<(), String>) {
    const ROUNDS: usize = 20;
    let bad: Vec<_> = (0..ROUNDS)
        .filter_map(|_| {
            reset(&place.root(), files);
            round().err()
        })
        .collect();
    assert!(bad.is_empty(), "{} of {ROUNDS}: {}", bad.len(), bad[0]);
}

fn same<T: PartialEq + std::fmt::Debug>(is: T, wanted: T) -> Result<(), String> {
    match is == wanted {
        true => Ok(()),
        false => Err(format!("{is:?} and not {wanted:?}")),
    }
}

/// The install without what a launcher only notes for itself.
fn installed(root: &Path) -> BTreeMap<String, String> {
    let mut files = content(root);
    files.retain(|name, _| !name.ends_with("checked.txt"));
    files
}

fn wanted(files: Files) -> BTreeMap<String, String> {
    let own = |(name, text): &(&str, &str)| ((*name).to_owned(), (*text).to_owned());
    files.iter().map(own).collect()
}

#[test]
fn two_launchers_that_update_one_mod_leave_the_whole_new_one() {
    let mut place = Place::new("two-mods");
    let m = catalog::find("AddViceNet").unwrap();
    offer_mod(
        &mut place,
        &[
            ("V/bin/plugins/ViceNet.asi", "net 2"),
            ("V/bin/scripts/n.luau", "n"),
        ],
    );
    let on = settings(&["AddViceNet", "ModMenu", "Mods"]);
    let old: Files = &[
        ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net 1"),
        ("addons/AddViceNet/version.txt", "1.0"),
        ("bin/plugins/ViceNet.asi", "net 1"),
    ];
    rounds(&place, old, || {
        let said = both(&place, |base, ui| {
            let done = catalog::update(base, ui, m, &on).unwrap();
            [ui.told(), done.iter().map(text::Text::english).collect()].concat()
        });
        let new = wanted(&[
            ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net 2"),
            ("addons/AddViceNet/files/bin/scripts/n.luau", "n"),
            ("addons/AddViceNet/version.txt", "2.0"),
        ]);
        same(installed(&place.root()), new)?;
        same(said.concat().join(" ").matches("ViceNet 2.0 is").count(), 2)
    });
}

#[test]
fn two_launchers_that_start_with_new_menus_put_in_whole_ones() {
    let mut place = Place::new("two-menus");
    let (v, k) = (&pins().vise, &pins().kerosene);
    place.pages.zip(
        "vise.zip",
        &[
            ("xinput1_4.dll", "proxy 2"),
            ("vise_core.dll", "core 2"),
            ("plugins/vise-menu.asi", "menu 2"),
        ],
    );
    place.pages.pinned(&v.instead, "vise.zip");
    place.pages.zip(
        "kerosene.zip",
        &[
            ("mods/ViceHook.dll", "host 2"),
            ("mods/Kerosene.asi", "menu 2"),
            ("mods/Kerosene/a", "data 2"),
        ],
    );
    place.pages.pinned(&k.file, "kerosene.zip");
    let old: Files = &[
        ("vise/xinput1_4.dll", "proxy"),
        ("vise/vise_core.dll", "core"),
        ("vise/plugins/vise-menu.asi", "menu"),
        ("vise/version.txt", &v.held_back[0]),
        ("bin/xinput1_4.dll", "proxy"),
        ("bin/vise_core.dll", "core"),
        ("bin/plugins/vise-menu.asi", "menu"),
        ("kerosene/mods/ViceHook.dll", "host"),
        ("kerosene/mods/Kerosene.asi", "menu"),
        ("kerosene/mods/Kerosene/a", "data"),
        ("kerosene/version.txt", "v0.1"),
        ("mods/ViceHook.dll", "host"),
        ("mods/Kerosene.asi", "menu"),
    ];
    let tag = |url: &str| url.rsplit('/').nth(1).unwrap().to_owned();
    let new = [
        ("vise/xinput1_4.dll", "proxy 2"),
        ("vise/vise_core.dll", "core 2"),
        ("vise/plugins/vise-menu.asi", "menu 2"),
        ("vise/version.txt", &tag(&v.instead.url)),
        ("bin/xinput1_4.dll", "proxy 2"),
        ("bin/vise_core.dll", "core 2"),
        ("bin/plugins/vise-menu.asi", "menu 2"),
        ("kerosene/mods/ViceHook.dll", "host 2"),
        ("kerosene/mods/Kerosene.asi", "menu 2"),
        ("kerosene/mods/Kerosene/a", "data 2"),
        ("kerosene/version.txt", &k.tag),
        ("mods/ViceHook.dll", "host 2"),
        ("mods/Kerosene.asi", "menu 2"),
        ("mods/Kerosene/a", "data 2"),
    ];
    rounds(&place, old, || {
        let is_in = both(&place, |base, ui| {
            let vise = vise_files::set(base, ui, true).unwrap();
            (vise, kerosene::set(base, ui, true).unwrap())
        });
        let mut files = installed(&place.root());
        files.retain(|name, _| !name.ends_with("vise-menu-settings.json"));
        same(files, wanted(&new))?;
        same(is_in, [(true, true); 2])
    });
}

#[test]
fn two_launchers_that_start_with_a_new_multiplayer_put_in_a_whole_one() {
    let mut place = Place::new("two-sixm");
    let files = ["sixm.dll", "sixm_host.dll"];
    for (file, text) in [("sixm.dll", "s2"), ("sixm_host.dll", "h2")] {
        fs::write(place.pages.dir.join(file), text).unwrap();
    }
    let (repo, sums) = (&pins().sixm.repo, place.pages.sums(&files));
    let release = place
        .pages
        .release(repo, "v2026.12.24.1", &files, Some(&sums));
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=40");
    place.pages.says(&url, format!("[{release}]"));
    let old: Files = &[
        ("sixm/mods/sixm_host.dll", "h1"),
        ("sixm/mods/sixm/sixm.dll", "s1"),
        ("sixm/version.txt", "v2026.12.01.1"),
        ("mods/sixm_host.dll", "h1"),
        ("mods/sixm/sixm.dll", "s1"),
    ];
    let new = wanted(&[
        ("sixm/mods/sixm_host.dll", "h2"),
        ("sixm/mods/sixm/sixm.dll", "s2"),
        ("sixm/version.txt", "v2026.12.24.1"),
        ("mods/sixm_host.dll", "h2"),
        ("mods/sixm/sixm.dll", "s2"),
    ]);
    rounds(&place, old, || {
        let is_in = both(&place, |base, ui| sixm::set(base, ui, true).unwrap());
        same(installed(&place.root()), new.clone())?;
        same(is_in, [true; 2])
    });
}

#[test]
fn two_launchers_that_keep_a_file_of_the_players_lose_none() {
    let place = Place::new("two-keep");
    let root = place.root();
    rounds(&place, &[("1", "one"), ("2", "two")], || {
        let start = Barrier::new(2);
        let keep = |name: &str| {
            start.wait();
            super::super::place::keep(&root.join(name), &root.join("yours").join("x"))
        };
        thread::scope(|threads| {
            let other = threads.spawn(|| keep("1"));
            let kept = [keep("2"), other.join().unwrap()];
            same(kept.iter().filter(|k| k.is_ok()).count(), 2)
        })?;
        let mut kept: Vec<_> = content(&root).into_values().collect();
        kept.sort();
        same(kept, vec!["one".to_owned(), "two".to_owned()])
    });
}

/// ViceNet 2.0 with two files, as this launcher installs it.
fn offer_two_files(place: &mut Place) {
    let files: Files = &[
        ("V/bin/plugins/ViceNet.asi", "net 2"),
        ("V/bin/scripts/n.luau", "n"),
    ];
    offer_mod(place, files);
}

const TWO_FILES: Files = &[
    ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "net 2"),
    ("addons/AddViceNet/files/bin/scripts/n.luau", "n"),
    ("addons/AddViceNet/version.txt", "2.0"),
];

#[test]
fn a_mod_with_files_missing_is_not_the_newest_but_fetched_again() {
    let mut place = Place::new("broken");
    offer_two_files(&mut place);
    let (root, base) = (place.root(), place.base());
    let files = root.join("addons").join("AddViceNet").join("files");
    let script = files.join("bin").join("scripts").join("n.luau");
    // As two launchers at once could leave it: the release's number and none of its files.
    tree(&root, &TWO_FILES[2..]);
    fs::create_dir(&files).unwrap();
    assert_eq!(update_mod(&base), ["ViceNet 2.0 is installed."]);
    assert_eq!(installed(&root), wanted(TWO_FILES));
    assert_eq!(update_mod(&base), ["ViceNet 2.0 is the newest."]);

    fs::remove_file(&script).unwrap();
    assert_eq!(update_mod(&base), ["ViceNet 2.0 is installed."]);
    assert_eq!(installed(&root), wanted(TWO_FILES));

    // The PowerShell launcher has installed a release with fewer files since, and keeps no list of them.
    fs::remove_file(&script).unwrap();
    tree(&root, &[("addons/AddViceNet/version.txt", "3.0")]);
    let m = catalog::find("AddViceNet").unwrap();
    assert_eq!(catalog::version(&base, m), "3.0");
}

#[test]
fn a_start_repairs_a_mod_now_and_then_and_names_one_that_stays_incomplete() {
    let mut place = Place::new("broken-start");
    offer_two_files(&mut place);
    let (root, online) = (place.root(), place.base());
    let offline = Base::testing(&root, Arc::new(Pages::default()));
    let script = root.join("addons/AddViceNet/files/bin/scripts/n.luau");
    let checked = root.join("addons/AddViceNet/checked.txt");
    // Without looks for newer ones.
    let on = settings(&["AddViceNet", "ModMenu", "Mods"]);
    let start = |base: &Base| {
        let ui = Script::default();
        let start = catalog::Start {
            settings: &on,
            bench: false,
            vise_in: true,
        };
        catalog::set_all(base, &ui, start).unwrap();
        ui.told().join(" ").contains("ViceNet is not complete")
    };
    assert!(!start(&online) && script.exists());

    fs::remove_file(&script).unwrap();
    assert!(start(&online), "looked for a moment ago");
    age(&checked, 24);
    assert!(start(&offline));
    assert!(
        root.join("bin/plugins/ViceNet.asi").exists(),
        "the rest is in the game"
    );
    assert!(!start(&online));
    assert!(script.exists());
}

/// A network that is so slow that another launcher installs another release meanwhile.
struct Overtaken(Pages, PathBuf, Files<'static>);

impl Web for Overtaken {
    fn text(&self, url: &str, seconds: u64) -> io::Result<String> {
        self.0.text(url, seconds)
    }

    fn redirect(&self, url: &str, seconds: u64) -> io::Result<String> {
        self.0.redirect(url, seconds)
    }

    fn file(&self, ui: &dyn Ui, file: Download, to: &Path, seconds: u64) -> Done {
        tree(&self.1, self.2);
        self.0.file(ui, file, to, seconds)
    }
}

const NEWER: Files = &[
    (
        "addons/AddProne/files/bin/plugins/prone-firing.asi",
        "newer",
    ),
    ("addons/AddProne/version.txt", "v99"),
];

#[test]
fn a_pinned_mod_does_not_replace_a_newer_one_of_another_launcher() {
    let mut place = Place::new("overtaken");
    let pin = catalog::find("AddProne").unwrap().pin.as_ref().unwrap();
    place
        .pages
        .zip("prone.zip", &[("prone-firing.asi", "pinned")]);
    let file = Pin {
        url: pin.url.clone(),
        sha: pin.sha.clone(),
    };
    place.pages.pinned(&file, "prone.zip");
    let root = place.root();
    let base = Base::testing(
        &root,
        Arc::new(Overtaken(place.pages.clone(), root.clone(), NEWER)),
    );
    let on = settings(&["AddProne", "ModMenu", "Mods"]);
    let start = catalog::Start {
        settings: &on,
        bench: false,
        vise_in: true,
    };
    catalog::set_all(&base, &Script::default(), start).unwrap();
    let in_game = [("bin/plugins/prone-firing.asi", "newer")];
    let mut files = installed(&root);
    files.retain(|name, _| !name.starts_with("mods/"));
    assert_eq!(files, wanted(&[NEWER, &in_game].concat()));
}

#[test]
fn an_update_ends_with_the_newest_release_also_after_another_launcher_put_in_an_older_one() {
    let mut place = Place::new("overtaken-update");
    offer_two_files(&mut place);
    const OLDER: Files = &[
        ("addons/AddViceNet/files/bin/plugins/ViceNet.asi", "older"),
        ("addons/AddViceNet/version.txt", "1.5"),
    ];
    let root = place.root();
    let web = Overtaken(place.pages.clone(), root.clone(), OLDER);
    let base = Base::testing(&root, Arc::new(web));
    assert_eq!(update_mod(&base), ["ViceNet 2.0 is installed."]);
    assert_eq!(installed(&root), wanted(TWO_FILES));
}

#[test]
fn the_folder_that_the_powershell_launcher_is_at_work_in_is_left_alone() {
    let mut place = Place::new("beside-ps");
    let v = &pins().vise;
    let new = [
        ("xinput1_4.dll", "proxy 2"),
        ("vise_core.dll", "core 2"),
        ("plugins/vise-menu.asi", "menu 2"),
    ];
    place.pages.zip("vise.zip", &new);
    place.pages.pinned(&v.first, "vise.zip");
    let root = place.root();
    tree(&root, &[("vise.new/plugins/half", "theirs")]);
    assert!(vise_files::set(&place.base(), &Script::default(), true).unwrap());
    let files = content(&root);
    assert_eq!(files["vise.new/plugins/half"], "theirs");
    assert_eq!(files["vise/vise_core.dll"], "core 2");
    let is_left = |name: &String| name.contains("jaxe-") || name.starts_with("vise.old");
    assert!(!files.keys().any(is_left), "{:?}", files.keys());
}

#[test]
fn a_launcher_waits_for_its_turn_and_says_when_it_does_not_come() {
    let mut place = Place::new("turn");
    offer_two_files(&mut place);
    place.pages.zip(
        "radio.zip",
        &[("R/station.asi", "x"), ("R/station/a.lsix", "x")],
    );
    place.pages.pinned(&pins().radio, "radio.zip");
    let root = place.root();
    let old: Files = &[
        (
            "addons/AddViceNet/files.old/bin/plugins/ViceNet.asi",
            "net 1",
        ),
        ("addons/AddViceNet/version.txt", "1.0"),
        ("bin/plugins/ViceNet.asi", "net 1"),
        ("mods/sixm_host.dll", "h1"),
        ("mods/Kerosene.asi", "menu"),
    ];
    tree(&root, old);
    let (other, mut base) = (place.base(), place.base());
    let m = catalog::find("AddViceNet").unwrap();
    let s = settings(&["AddViceNet", "ModMenu", "Mods"]);
    type Act<'a> = &'a dyn Fn(&Base, &Script) -> Done;
    let acts: [Act; 5] = [
        &|base, ui| catalog::update(base, ui, m, &s).map(drop),
        &|base, ui| vise_files::set(base, ui, false).map(drop),
        &|base, ui| sixm::set(base, ui, false).map(drop),
        &|base, ui| kerosene::set(base, ui, false).map(drop),
        &|base, ui| radio::install(base, ui).map(drop),
    ];
    let turn = Turn::take(&other).unwrap();
    base.patience = Duration::from_millis(50);
    for act in acts {
        let late = act(&base, &Script::default());
        assert_eq!(late, Err(text!("addons.otherLauncher").into()));
        let gone = Script::default();
        gone.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(act(&base, &gone), Err(Stop::Cancelled));
    }
    // Also what looks like an update that was cut off: the other launcher is at it.
    assert_eq!(installed(&root), wanted(old));

    base.patience = Duration::from_secs(60);
    thread::scope(|threads| {
        let update = threads.spawn(|| update_mod(&base));
        thread::sleep(Duration::from_millis(100));
        assert!(!update.is_finished());
        drop(turn);
        assert_eq!(update.join().unwrap(), ["ViceNet 2.0 is installed."]);
    });
}

#[test]
fn what_a_stopped_launcher_left_is_removed_once_nobody_can_be_at_work_in_it() {
    let place = Place::new("left");
    let (root, base) = (place.root(), place.base());
    let left: Files = &[
        ("addons/jaxe-AddViceNet-12-0/download", "gigabytes"),
        ("addons/AddViceNet/jaxe-files-12-3/new/x", ""),
        ("sixm/jaxe-mods-1-2/new/x", ""),
        ("jaxe-vise-1-2/new/x", ""),
        ("jaxe-kerosene-1-2/new/x", ""),
    ];
    // Of the player's, of the PowerShell launcher, or with a file in it that could not go back to its place.
    let kept: Files = &[
        ("addons/jaxe-AddViceNet-12-0.zip", ""),
        ("addons/jaxe-AddViceNet-mine-0/x", ""),
        ("addons/jaxe-AddViceNet-12/x", ""),
        ("addons/jaxe-other-1-2/x", ""),
        ("addons/AddViceNet.new-0123/x", ""),
        ("addons/AddViceNet/yours/jaxe-files-1-2/x", ""),
        ("bin/jaxe-package-1-2/old0", ""),
        ("vise/version.txt", ""),
    ];
    tree(&root, left);
    tree(&root, kept);
    let day = Duration::from_secs(24 * 3600);
    let all = content(&root);
    clean_up(&base, SystemTime::now() + day - Duration::from_secs(60));
    assert_eq!(content(&root), all);
    clean_up(&base, SystemTime::now() + day + Duration::from_secs(60));
    assert_eq!(content(&root), wanted(kept));
    assert!(!root.join("addons/jaxe-AddViceNet-12-0").exists());
}

#[test]
fn a_download_that_still_grows_and_a_link_are_not_left_over() {
    let place = Place::new("not-left");
    let (root, base) = (place.root(), place.base());
    let download = root.join("addons").join("jaxe-AddViceNet-12-0");
    tree(
        &root,
        &[
            ("addons/jaxe-AddViceNet-12-0/files/download", "x"),
            ("vise/x", ""),
        ],
    );
    let link = root.join("jaxe-vise-3-4");
    testing::link(&root.join("vise"), &link);
    let now = SystemTime::now();
    let set = |path: &Path, hours: u64| {
        let time = now - Duration::from_secs(hours * 3600);
        #[cfg(unix)]
        let file = File::open(path);
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, without which no folder is opened.
            let mut options = File::options();
            options.access_mode(0x100).custom_flags(0x0200_0000);
            options.open(path)
        };
        file.unwrap().set_modified(time).unwrap();
    };
    for folder in [&download, &download.join("files"), &root.join("vise")] {
        set(folder, 30);
    }
    clean_up(&base, now);
    assert!(download.exists() && link.join("x").exists());
    set(&download.join("files").join("download"), 25);
    clean_up(&base, now);
    assert!(!download.exists() && link.join("x").exists());
}
