//! Saves are made up here: a few bytes in the layout of the engine.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use super::tree::harm::{self, Harm};
use super::tree::{self, Lock};
use super::*;
use crate::testing::{self, Test, link};
use crate::ui::{Console, Question, Script, Stop};

mod faults;
mod links;

thread_local! {
    static RUNS: Cell<bool> = const { Cell::new(false) };
}

/// Whether the game runs, for `closed`. What else runs on this computer must not matter to a test.
pub fn runs() -> bool {
    RUNS.get()
}

pub fn set_runs(on: bool) {
    RUNS.set(on);
}

pub const TITLE: &str = "7952987A";

/// A slot's `manifest`: its name twice, then the names of its files `0`, `1`, ...
pub fn manifest(name: &str, blobs: &[&str]) -> Vec<u8> {
    let texts = [name, name].into_iter().chain(blobs.iter().copied());
    let text = |t: &str| [&(t.len() as u32).to_le_bytes(), t.as_bytes()].concat();
    texts.flat_map(text).collect()
}

/// Writes a file that looks as if it was made some time ago.
pub fn put(path: PathBuf, content: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    set_time(&path, MADE);
}

const MADE: u64 = 1_700_000_000;

fn set_time(file: &Path, seconds: u64) {
    let file = File::options().write(true).open(file).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    file.set_modified(time).unwrap();
}

/// A version of a slot in the folder of an account.
pub fn slot(account: &Path, name: &str, version: u32, content: &str) {
    let folder = account
        .join(format!("{name}~f3a9"))
        .join(format!("v{version}"));
    put(folder.join("0"), content);
    put(folder.join("1"), "more");
    let manifest = manifest(name, &["Save Game Data", "Extra"]);
    put(folder.join("manifest"), manifest);
    set_time(&folder.join("manifest"), MADE + u64::from(version));
}

/// The account's folder in a `saves` folder.
pub fn account_in(saves: &Path) -> PathBuf {
    let account = account_of(TITLE);
    saves.join(account.split('\\').collect::<PathBuf>())
}

/// An install in the game's folder, where the title is found without a setting.
pub fn install(name: &str) -> Test {
    with_game(testing::ctx(name))
}

pub fn with_game(test: Test) -> Test {
    let game = format!(r#"<Game><TitleId>{TITLE}</TitleId><Executable Name="Game.exe"/></Game>"#);
    test.file("MicrosoftGame.Config", game);
    test
}

pub type Files = BTreeMap<String, Option<Vec<u8>>>;

/// Every file with its content and every empty folder with none, by its path below `root`. Locks are left out.
pub fn content(root: &Path) -> Files {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        let name = |path: &Path| {
            let path = path.strip_prefix(root).unwrap();
            path.to_string_lossy().replace('\\', "/")
        };
        if entries.is_empty() {
            found.insert(name(&folder), None);
        }
        for path in entries {
            if path.is_dir() {
                folders.push(path);
            } else if !path.ends_with(".import.lock") {
                // A dead link has nothing to read.
                let data = (!tree::is_dead(&path)).then(|| fs::read(&path).unwrap());
                found.insert(name(&path), data);
            }
        }
    }
    found
}

/// A zip of what is in a folder.
pub fn zip_of(from: &Path, to: &Path) {
    use std::io::Write;
    let options = zip::write::SimpleFileOptions::default();
    let time = zip::DateTime::from_date_and_time(2024, 5, 6, 7, 8, 10).unwrap();
    let mut zip = zip::ZipWriter::new(File::create(to).unwrap());
    for (name, data) in content(from) {
        if let Some(data) = data {
            zip.start_file(name, options.last_modified_time(time))
                .unwrap();
            zip.write_all(&data).unwrap();
        }
    }
    zip.finish().unwrap();
}

/// Gives the second of two entries with names of one length the name of the first. No program writes such a zip, but
/// some read it.
pub fn same_names(zip: &Path, first: &str, second: &str) {
    assert_eq!(first.len(), second.len());
    let mut data = fs::read(zip).unwrap();
    let (from, to) = (second.as_bytes(), first.as_bytes());
    let mut found = 0;
    for at in 0..=data.len() - from.len() {
        if &data[at..at + from.len()] == from {
            data[at..at + from.len()].copy_from_slice(to);
            found += 1;
        }
    }
    // Before its data, and in the list at the end.
    assert_eq!(found, 2);
    fs::write(zip, data).unwrap();
}

/// The player's saves and what is made of them, and another launcher to import from.
struct World {
    test: Test,
    place: Place,
    other: PathBuf,
}

impl World {
    /// With a story and a storage in both.
    fn new(name: &str) -> Self {
        let test = install(name);
        let place = place(&test).unwrap();
        let account = account_in(&place.saves());
        slot(&account, "SARC0001", 3, "my story");
        slot(&account, "Player", 1, "my settings");
        put(place.here().join("storage/state"), "mine");
        put(place.here().join("settings.ini"), "choices");
        let other = test.dir().join("other");
        slot(
            &account_in(&other.join("saves")),
            "SARC0002",
            1,
            "their story",
        );
        put(other.join("storage/state"), "theirs");
        Self { test, place, other }
    }

    fn mine(&self) -> Files {
        content(&self.place.here())
    }

    fn import(&self, restore: bool, ui: &dyn Ui) -> Done {
        import::import(&self.place, &self.other, restore, ui).map(|_| ())
    }

    /// The backups made before imports.
    fn backups(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(self.place.backups.join(TITLE))
            .into_iter()
            .flatten();
        let mut found: Vec<_> = entries.map(|e| e.unwrap().path()).collect();
        found.retain(|path| !path.ends_with("auto"));
        found.sort();
        found
    }

    /// Folders with work in progress.
    fn leftovers(&self) -> Vec<String> {
        let all = content(self.test.dir());
        let marks = [".import-", ".pending-", ".new-", ".migration-", ".tmp"];
        let left = |name: &&String| marks.iter().any(|mark| name.contains(mark));
        all.keys().filter(left).cloned().collect()
    }
}

/// What lies below a folder, by the start of its path.
fn only(all: &Files, part: &str) -> Files {
    let own = all.iter().filter(|(name, _)| name.starts_with(part));
    own.map(|(name, data)| (name.clone(), data.clone()))
        .collect()
}

/// Gives up when it is asked for the n-th time.
struct Quits {
    after: usize,
    asked: AtomicUsize,
}

impl Ui for Quits {
    fn step(&self, _: Text, _: Option<f64>) {}
    fn ask(&self, _: Question) -> Option<usize> {
        None
    }
    fn toast(&self, _: &'static str, _: Text) {}
    fn pick(&self, _: crate::ui::Pick) -> Option<PathBuf> {
        None
    }
    fn cancelled(&self) -> bool {
        self.asked.fetch_add(1, Ordering::Relaxed) >= self.after
    }
}

#[test]
fn cancelling_an_import_or_an_export_at_any_moment_changes_nothing() {
    let zip = |world: &World| world.test.dir().join("out.zip");
    type Work = fn(&World, &dyn Ui, &Path) -> Done;
    let works: [Work; 3] = [
        |world, ui, _| world.import(false, ui),
        |world, ui, to| portable::export(&world.place, to, ui),
        |world, ui, _| {
            profiles::create(&world.test.install, "Second", Some(&world.place), ui).map(|_| ())
        },
    ];
    for work in works {
        for after in 0.. {
            let world = World::new("cancel");
            let before = content(world.test.dir());
            let ui = Quits {
                after,
                asked: AtomicUsize::new(0),
            };
            let result = work(&world, &ui, &zip(&world));
            if result.is_ok() {
                assert!(after > 3, "{after}");
                break;
            }
            assert_eq!(result, Err(Stop::Cancelled));
            let now = content(world.test.dir());
            let new: Vec<_> = now
                .iter()
                .filter(|(k, v)| before.get(*k) != Some(v))
                .collect();
            assert!(new.iter().all(|(_, data)| data.is_none()), "{new:?}");
            assert_eq!(
                only(&now, "local/jaxe/data"),
                only(&before, "local/jaxe/data")
            );
        }
    }
}

#[test]
fn nothing_is_changed_while_the_game_runs() {
    let world = World::new("runs");
    put(world.test.dir().join("jaxe/bench/save/x"), "");
    let before = content(world.test.dir());
    let install = &world.test.install;
    let zip = world.test.dir().join("out.zip");
    set_runs(true);
    let results = [
        world.import(false, &Console),
        world.import(true, &Console),
        portable::export(&world.place, &zip, &Console),
        profiles::create(install, "New", None, &Console).map(|_| ()),
        profiles::rename(install, "default", "New"),
        profiles::set(install, "default", true),
    ];
    set_runs(false);
    assert!(results.iter().all(Result::is_err), "{results:?}");
    assert_eq!(content(world.test.dir()), before);
    // Looking at the active one is no change.
    set_runs(true);
    profiles::set(install, "default", false).unwrap();
    set_runs(false);
}

#[test]
fn a_file_that_cannot_be_read_stops_an_import_before_anything_moves() {
    let world = World::new("locked");
    let before = world.mine();
    let file = account_in(&world.other.join("saves")).join("SARC0002~f3a9/v1/0");
    let held = testing::unreadable(&file);
    let result = world.import(false, &Console);
    drop(held);
    assert!(result.is_err());
    assert_eq!(world.mine(), before);
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn saves_that_cannot_be_looked_at_are_not_taken_for_none() {
    let world = World::new("closed-saves");
    let before = world.mine();
    let saves = world.place.saves();
    let held = testing::unreadable(&saves);
    let results = [
        backup_before_start(&world.test).flatten(),
        install_bundled(&world.test),
        world.import(false, &Console),
    ];
    drop(held);
    assert!(results.iter().all(Result::is_err), "{results:?}");
    assert_eq!(world.mine(), before);
}

/// A first save that a crash or a full disk cut off, as the engine leaves it: a staged version, or nothing yet.
fn unfinished(account: &Path) {
    put(account.join("SARC0004~f3a9/v1.new/0"), "half");
    fs::create_dir_all(account.join("SARC0005~f3a9")).unwrap();
}

#[test]
fn a_slot_that_never_finished_a_save_stops_no_backup_export_or_restore_of_the_others() {
    let world = World::new("unfinished");
    let account = account_in(&world.place.saves());
    unfinished(&account);
    let before = world.mine();
    backup_before_start(&world.test).flatten().unwrap();
    assert_eq!(world.mine(), before);

    // The backup is offered, with the whole folder in it.
    let backups = sources::backups(&world.place);
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].slots, "SARC0001");
    let copy = backups[0].path.parent().unwrap();
    assert_eq!(only(&content(copy), "saves/"), only(&before, "saves/"));

    let zip = world.test.dir().join("out.zip");
    portable::export(&world.place, &zip, &Console).unwrap();
    import::run(&world.place, &backups[0].path.clone(), true, &Console).unwrap();
    assert_eq!(only(&world.mine(), "saves/"), only(&before, "saves/"));
    import::run(&world.place, &zip, true, &Console).unwrap();
    assert!(account.join("SARC0001~f3a9/v3/0").is_file());
}

#[test]
fn a_list_says_what_each_story_save_is_and_changes_nothing() {
    use super::header::tests::header;
    use chrono::{DateTime, Local};

    let world = World::new("details");
    let account = account_in(&world.other.join("saves"));
    let saved = SystemTime::now() - Duration::from_secs(3600);
    let seconds = saved
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let story = |name: &str, version: u32, raw: Vec<u8>| {
        slot(&account, name, version, "");
        put(account.join(format!("{name}~f3a9/v{version}/0")), raw);
    };
    story(
        "SARC0003",
        2,
        header("SARC0003", "Gone\r\nFishing", 2.97, seconds),
    );
    story(
        "SARC0015",
        7,
        header("SARC0015", "(Autosave) Company Cars", 70.29, seconds),
    );
    // A newer version that is incomplete, and a staged one, are not the save the game loads.
    let other = header("SARC0015", "Not this one", 99.0, seconds);
    put(account.join("SARC0015~f3a9/v8/0"), &other);
    put(account.join("SARC0015~f3a9/v8/manifest"), "half");
    put(account.join("SARC0015~f3a9/v9.new/0"), &other);
    // The save of another slot, and one that is no story save.
    story(
        "SARC0004",
        1,
        header("SARC0003", "Day Release", 5.0, seconds),
    );
    let mut kind = header("SARC0005", "Day Release", 5.0, seconds);
    kind[0x8] = 2;
    story("SARC0005", 1, kind);

    let before = content(world.test.dir());
    let homes = sources::Homes {
        known: vec![world.other.clone()],
        around: None,
        apps: vec![],
    };
    let found = sources::others(&world.place, &homes);
    let list = sources::show(world.place.clone(), false, found);
    let list = serde_json::to_value(list).unwrap();
    assert_eq!(content(world.test.dir()), before);

    let item = &list["items"][0];
    assert_eq!(
        item["slots"],
        "SARC0002, SARC0003, SARC0004, SARC0005, SARC0015"
    );
    let time = DateTime::<Local>::from(saved).format("%Y-%m-%d %H:%M");
    let about = |title: &str, percent: f64, autosave: bool| serde_json::json!({ "title": title, "percent": percent, "saved": time.to_string(), "autosave": autosave });
    let expected = serde_json::json!([
        { "slot": "SARC0002", "about": null },
        { "slot": "SARC0003", "about": about("Gone Fishing", 3.0, false) },
        { "slot": "SARC0004", "about": null },
        { "slot": "SARC0005", "about": null },
        { "slot": "SARC0015", "about": about("(Autosave) Company Cars", 70.3, true) },
    ]);
    let story = item["story"].as_array().unwrap();
    for (found, expected) in story.iter().zip(expected.as_array().unwrap()) {
        assert_eq!(found["slot"], expected["slot"]);
        assert_eq!(
            found["about"].is_null(),
            expected["about"].is_null(),
            "{found}"
        );
        for name in ["title", "saved", "autosave"] {
            assert_eq!(found["about"][name], expected["about"][name], "{found}");
        }
        let percent = |about: &Value| about["percent"].as_f64().unwrap_or(-1.0);
        assert!(
            (percent(&found["about"]) - percent(&expected["about"])).abs() < 1e-4,
            "{found}"
        );
    }
    assert_eq!(story.len(), 5);

    // Saves with only the player's settings have no story to tell.
    let player = install("details-player");
    let place = place(&player).unwrap();
    let old = place.auto().join("save-20200101-000000-000/saves");
    slot(&account_in(&old), "Player", 1, "settings");
    let list = sources::show(place.clone(), true, sources::backups(&place));
    let list = serde_json::to_value(list).unwrap();
    assert_eq!(list["items"][0]["slots"], "Player");
    assert_eq!(list["items"][0]["story"], serde_json::json!([]));
}

#[test]
fn a_slot_with_an_incomplete_newest_version_is_backed_up_with_the_one_before() {
    let world = World::new("recovered-backup");
    let account = account_in(&world.place.saves());
    put(account.join("SARC0001~f3a9/v4/manifest"), "half");
    backup_before_start(&world.test).flatten().unwrap();
    let backups = sources::backups(&world.place);
    assert_eq!(backups.len(), 1);
    let slots = slots::read(&account_in(&backups[0].path), false).unwrap();
    let story = slots.iter().find(|slot| slot.name == "SARC0001").unwrap();
    assert_eq!(story.recovered.as_deref(), Some("v3"));
    assert!(story.version.ends_with("SARC0001~f3a9/v3"));
}

#[test]
fn saves_without_a_complete_slot_make_no_backup() {
    // Versions of which none is whole were a save once: that still stops the backup, and no good one goes for it.
    let world = World::new("broken-backup");
    let account = account_in(&world.place.saves());
    put(account.join("SARC0009~f3a9/v1/manifest"), "half");
    put(account.join("SARC0009~f3a9/v2.new/0"), "half");
    let result = backup_before_start(&world.test);
    assert_eq!(result, Err(text!("saves.noVersion", "SARC0009").into()));
    assert_eq!(sources::backups(&world.place).len(), 0);
    assert_eq!(world.leftovers(), Vec::<String>::new());

    // Only slots that never finished a save, and no slots at all: nothing to keep.
    for (name, make) in [
        ("unfinished-only", unfinished as fn(&Path)),
        ("no-slots", |account| put(account.join("notes/x"), "x")),
    ] {
        let test = install(name);
        let place = place(&test).unwrap();
        make(&account_in(&place.saves()));
        backup_before_start(&test).flatten().unwrap();
        assert_eq!(sources::backups(&place).len(), 0, "{name}");
        assert!(!content(test.dir()).keys().any(|n| n.contains("save-")));
        let zip = test.dir().join("out.zip");
        let result = portable::export(&place, &zip, &Console);
        assert_eq!(result, Err(text!("saves.noComplete").into()), "{name}");
    }
}

/// Only Windows keeps a folder with an open file from being moved.
#[cfg(windows)]
#[test]
fn an_open_file_in_the_current_storage_brings_the_moved_saves_back() {
    let world = World::new("open");
    let before = world.mine();
    let open = File::open(world.place.here().join("storage/state")).unwrap();
    assert!(world.import(false, &Console).is_err());
    drop(open);
    assert_eq!(world.mine(), before);
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn two_launchers_that_import_at_once_lose_nothing() {
    for _ in 0..10 {
        let world = World::new("two");
        let before = world.mine();
        let second = world.test.dir().join("second");
        slot(
            &account_in(&second.join("saves")),
            "SARC0003",
            1,
            "a third story",
        );
        let results: Vec<Done> = std::thread::scope(|scope| {
            let work = [&world.other, &second].map(|from| {
                let place = &world.place;
                scope.spawn(move || import::import(place, from, false, &Console).map(|_| ()))
            });
            work.into_iter().map(|w| w.join().unwrap()).collect()
        });
        let done = results.iter().filter(|r| r.is_ok()).count();
        let backups = world.backups();
        assert!(done >= 1 && backups.len() == done, "{results:?}");
        // The first backup has what was there, each later one what the import before it put there.
        assert_eq!(
            only(&content(&backups[0]), "saves/"),
            only(&before, "saves/")
        );
        let sources = [&world.other, &second].map(|from| only(&content(from), "saves/"));
        assert!(sources.contains(&only(&world.mine(), "saves/")));
        assert!(
            backups[1..]
                .iter()
                .all(|b| sources.contains(&only(&content(b), "saves/")))
        );
        assert_eq!(world.leftovers(), Vec::<String>::new());
    }
}

#[test]
fn an_import_waits_for_no_other_launcher_and_says_so() {
    let world = World::new("held");
    let before = world.mine();
    let _lock = Lock::take(&world.place.here()).unwrap();
    let result = world.import(false, &Console);
    assert_eq!(result, Err(text!("saves.locked").into()));
    assert_eq!(world.mine(), before);
}

#[test]
fn an_unknown_or_half_profile_is_never_replaced_by_another() {
    let world = World::new("profiles");
    let install = &world.test.install;
    let id = profiles::create(install, "Second", None, &Console).unwrap();
    profiles::set(install, &id, true).unwrap();
    let home = install.shared().join("save-identities");
    assert_eq!(data_root(&world.test), home.join(&id).join("data"));
    assert_eq!(identity_name(&world.test), "Second");
    assert_eq!(
        identity_list(&world.test),
        format!("{id}=Second|default=Default")
    );

    let unavailable = |why: &str| {
        // Its own folder, or one that nobody uses. Never the default's.
        assert!(data_root(&world.test).starts_with(&home), "{why}");
        assert!(
            profiles::folders(&world.test.install)
                .backups
                .starts_with(&home),
            "{why}"
        );
        let error = Err(text!("saves.unavailable").into());
        assert_eq!(
            set_identity(&world.test, &active_identity(&world.test), false),
            error
        );
        assert_eq!(place(&world.test).map(|_| ()), error);
        assert_eq!(backup_before_start(&world.test).flatten(), error);
        assert_eq!(install_bundled(&world.test), error);
        assert_eq!(identity_list(&world.test) + &identity_name(&world.test), "");
        initialize_title(&world.test, TITLE).unwrap();
    };
    let name = home.join(&id).join("name.txt");
    fs::remove_file(&name).unwrap();
    unavailable("no name");
    fs::write(&name, "a/b").unwrap();
    unavailable("odd name");
    fs::write(&name, "Second").unwrap();
    fs::rename(home.join(&id).join("data"), home.join("moved")).unwrap();
    unavailable("no data");
    for active in ["", "../../x", "DEFAULT", "0123456789abcdef0123456789abcdef"] {
        fs::write(home.join("active.txt"), active).unwrap();
        unavailable(active);
    }
    // A record that is there but cannot be read.
    fs::remove_file(home.join("active.txt")).unwrap();
    fs::create_dir(home.join("active.txt")).unwrap();
    unavailable("unreadable");
    fs::remove_dir(home.join("active.txt")).unwrap();
    assert_eq!(identity_name(&world.test), "Default");
}

#[test]
fn a_zip_with_odd_content_changes_nothing() {
    use std::io::Write;
    let entry = |name: &str| format!("{name}/SARC0001~a/v1/0");
    let manifest = manifest("SARC0001", &["Save Game Data"]);
    let cases = [
        vec!["../../SARC0001~a/v1/0".to_owned()],
        vec!["C:/SARC0001~a/v1/0".to_owned()],
        vec![entry("x"), entry("X")],
        vec!["CON/x".to_owned()],
    ];
    for names in cases {
        let world = World::new("odd-zip");
        let zip = world.test.dir().join("save.zip");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for name in names.iter().chain([&"x/SARC0001~a/v1/manifest".to_owned()]) {
            writer.start_file(name, options).unwrap();
            writer.write_all(&manifest).unwrap();
        }
        writer.finish().unwrap();
        let before = content(world.test.dir());
        assert!(
            import::import(&world.place, &zip, false, &Console).is_err(),
            "{names:?}"
        );
        assert_eq!(content(world.test.dir()), before);
    }
}

#[test]
fn a_zip_with_one_name_twice_changes_nothing() {
    let world = World::new("twice-zip");
    let from = world.test.dir().join("from");
    slot(&account_in(&from.join("saves")), "SARC0002", 1, "whole");
    let extra = account_in(&from.join("saves")).join("SARC0002~f3a9/v1/2");
    put(extra, "other");
    let zip = world.test.dir().join("save.zip");
    zip_of(&from, &zip);
    import::import(&world.place, &zip, false, &Console).unwrap();
    let before = world.mine();
    same_names(&zip, "SARC0002~f3a9/v1/0", "SARC0002~f3a9/v1/2");
    let result = import::import(&world.place, &zip, false, &Console).map(|_| ());
    assert_eq!(result, Err(text!("saves.badZip").into()));
    assert_eq!(world.mine(), before);
    assert_eq!(world.leftovers(), Vec::<String>::new());
}

#[test]
fn without_a_game_folder_each_tool_says_what_the_script_says() {
    let test = testing::ctx("no-game");
    let ended = |tool: &str, input: serde_json::Value| {
        action(&test.ctx, tool, input).unwrap();
        loop {
            let news = test.events().pop();
            match news {
                Some((_, news)) if news["type"] == "ended" && !test.ctx.jobs.busy() => {
                    return news["lines"][0]["key"].clone();
                }
                _ => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    };
    let none = || serde_json::Value::Null;
    assert_eq!(ended("file", none()), "saves.pickGame");
    assert_eq!(ended("preset", none()), "saves.pickGame");
    assert_eq!(ended("folder", none()), "save.pickGame");
    assert_eq!(ended("resetGame", none()), "save.pickGame");
    let copy = serde_json::json!({ "what": "copy", "id": "default", "name": "Second" });
    assert_eq!(ended("profile", copy), "saves.nothingToCopy");
}

#[test]
fn an_export_never_replaces_a_file() {
    let world = World::new("export");
    let zip = world.test.file("out.zip", "mine");
    let result = portable::export(&world.place, &zip, &Console);
    assert_eq!(result, Err(text!("bindings.exists").into()));
    assert_eq!(fs::read(&zip).unwrap(), b"mine");
    let inside = world.place.here().join("x.zip");
    let result = portable::export(&world.place, &inside, &Console);
    assert_eq!(result, Err(text!("saves.outside").into()));
}

#[test]
fn the_window_gets_a_list_and_only_an_item_of_it_can_be_picked() {
    let world = World::new("window");
    let ctx = &world.test.ctx;
    world.import(false, &Console).unwrap();
    let input = serde_json::json!({ "restore": true });
    let list = action(ctx, "sources", input).unwrap();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"]["key"], "saves.beforeImport");
    assert_eq!(items[0]["slots"], "SARC0001");
    // A save that says nothing about itself is named by its slot.
    let story = serde_json::json!([{ "slot": "SARC0001", "about": null }]);
    assert_eq!(items[0]["story"], story);

    let number = list["list"].as_u64().unwrap();
    assert!(sources::picked(number, 1).is_none() && sources::picked(number + 1, 0).is_none());
    let choice = |item| serde_json::from_value(serde_json::json!({ "list": number, "item": item }));
    let script = Script::answering(&[Some(1)]);
    tools::from_list(ctx, &script, &choice(0).unwrap()).unwrap();
    assert!(world.place.saves().join("0009000000000001").exists());
    assert_eq!(world.backups().len(), 1);
    let script = Script::answering(&[Some(0), Some(0)]);
    tools::from_list(ctx, &script, &choice(0).unwrap()).unwrap();
    assert!(script.told()[1].starts_with("Save restored.\nPrevious save backed up in "));
    assert_eq!(
        fs::read(world.place.here().join("storage/state")).unwrap(),
        b"mine"
    );

    // A backup of one profile is not put into another.
    let install = &world.test.install;
    let id = profiles::create(install, "Second", None, &Console).unwrap();
    profiles::set(install, &id, true).unwrap();
    let result = tools::from_list(ctx, &Script::default(), &choice(0).unwrap());
    assert_eq!(result, Err(text!("saves.outdated").into()));
}
