//! Adding a mod from a file, and deleting it again with what came with it. Only this launcher has it, so there is
//! nothing to compare with but what `jaxe.ps1` makes of the result: `parity` has that.

use std::io::Write;

use serde_json::{Value, json};

use super::super::add::{self, Limits, Staged};
use super::super::{action, added, delete, dragged, dropped, order};
use super::*;
use crate::actions::Refusal;
use crate::ctx::Ctx;
use crate::job;
use crate::testing;
use crate::text::Text;
use crate::ui::{Pick, Question, Script, Stop, Ui};

const LIMITS: Limits = Limits {
    bytes: 1 << 20,
    files: 100,
};

/// A file to pick, outside the install.
fn picked(place: &Place, name: &str, content: &str) -> PathBuf {
    let path = place.pages.dir.join(name);
    fs::write(&path, content).unwrap();
    path
}

fn zipped(place: &Place, name: &str, files: Files) -> PathBuf {
    place.pages.zip(name, files);
    place.pages.dir.join(name)
}

fn look(place: &Place, source: &Path) -> Done<Staged> {
    add::stage_within(&place.base(), &Script::default(), source, LIMITS)
}

/// The key of the text that says why not.
fn why<T>(done: Done<T>) -> String {
    match done {
        Err(Stop::Failed(lines)) => lines[0].key.clone(),
        Err(Stop::Cancelled) => "cancelled".to_owned(),
        Ok(_) => "done".to_owned(),
    }
}

fn record(root: &Path) -> Value {
    let text = fs::read(root.join("addons").join("added-mods.json")).unwrap();
    let mut record: Value = serde_json::from_slice(&text).unwrap();
    for package in record["added"].as_array_mut().unwrap() {
        package.as_object_mut().unwrap().remove("at");
    }
    record
}

/// The install without the copies that are being looked at.
fn whole(root: &Path) -> BTreeMap<String, String> {
    let mut files = content(root);
    files.retain(|name, _| !name.starts_with("addons/jaxe-mod-add-"));
    files
}

/// The same without the record, which only this launcher writes.
fn install(root: &Path) -> BTreeMap<String, String> {
    let mut files = whole(root);
    files.remove("addons/added-mods.json");
    files
}

fn names(root: &Path) -> Vec<String> {
    install(root).into_keys().collect()
}

#[test]
fn a_dll_and_an_asi_are_added_as_they_were_shown() {
    let place = Place::new("add-single");
    let (root, base) = (place.root(), place.base());
    for (name, text) in [("Foo.dll", "a dll"), ("Bar.ASI", "an asi")] {
        let source = picked(&place, name, text);
        let before = install(&root);
        let staged = look(&place, &source).unwrap();
        assert_eq!(install(&root), before, "a look changes nothing");
        let plan = &staged.plan;
        assert_eq!((plan.source.as_str(), plan.size), (name, text.len() as u64));
        assert_eq!(plan.sha256, sha256(&source).unwrap());
        assert_eq!((plan.files, plan.bytes), (1, text.len() as u64));
        assert_eq!(plan.mods.len(), 1);
        assert_eq!(plan.mods[0].name, name);
        assert_eq!(plan.mods[0].sha256, plan.sha256);
        assert_eq!(
            (plan.mods[0].version.as_str(), plan.mods[0].product.as_str()),
            ("", "")
        );
        assert!(plan.with.is_empty() && plan.replaces.is_empty() && plan.off.is_empty());
        // The picked file may go: what was shown is the copy.
        fs::remove_file(&source).unwrap();
        add::add(&base, &Script::default(), &staged).unwrap();
        assert_eq!(install(&root)[&format!("mods/{name}")], text);
    }
    assert_eq!(names(&root), ["mods/Bar.ASI", "mods/Foo.dll"]);
    let both = json!({ "added": [
        { "mods": ["Foo.dll"], "with": [], "from": "Foo.dll", "sha256": sha256(&root.join("mods/Foo.dll")).unwrap() },
        { "mods": ["Bar.ASI"], "with": [], "from": "Bar.ASI", "sha256": sha256(&root.join("mods/Bar.ASI")).unwrap() },
    ] });
    assert_eq!(record(&root), both);
    let rules = order::list(&base).unwrap();
    let rules: Vec<_> = rules.iter().map(|r| (r.name.as_str(), r.on)).collect();
    assert_eq!(rules, [("Bar.ASI", true), ("Foo.dll", true)]);
}

#[test]
fn a_zip_is_added_from_the_folder_that_has_its_mod() {
    let place = Place::new("add-zip");
    let (root, base) = (place.root(), place.base());
    tree(&root, &[("mods/shared/theirs.txt", "theirs")]);
    let zip = zipped(
        &place,
        "Foo-1.2.zip",
        &[
            ("Foo 1.2/Foo.asi", "mod"),
            ("Foo 1.2/Foo.ini", "settings"),
            ("Foo 1.2/Foo/data.bin", "data"),
            ("Foo 1.2/Foo/more/deep.txt", "deep"),
            ("Foo 1.2/shared/mine.txt", "mine"),
            ("Foo 1.2/empty/", ""),
        ],
    );
    let staged = look(&place, &zip).unwrap();
    let plan = &staged.plan;
    assert_eq!(plan.mods.len(), 1);
    assert_eq!(
        (plan.mods[0].name.as_str(), plan.mods[0].size),
        ("Foo.asi", 3)
    );
    assert_eq!(plan.with, ["Foo\\", "Foo.ini", "shared\\"]);
    assert_eq!((plan.files, plan.bytes), (5, 3 + 8 + 4 + 4 + 4));
    assert_eq!(plan.sha256, sha256(&zip).unwrap());
    add::add(&base, &Script::default(), &staged).unwrap();
    assert_eq!(
        names(&root),
        [
            "mods/Foo.asi",
            "mods/Foo.ini",
            "mods/Foo/data.bin",
            "mods/Foo/more/deep.txt",
            "mods/shared/mine.txt",
            "mods/shared/theirs.txt",
        ]
    );
    // A folder that the add made is its own as a whole; of one that was there only its files are.
    assert_eq!(
        record(&root)["added"][0]["with"],
        json!(["Foo/", "Foo.ini", "shared/mine.txt"])
    );

    // The top of an install, with a note beside it.
    let other = zipped(
        &place,
        "other.zip",
        &[
            ("readme.txt", "read"),
            ("mods/Other.dll", "other"),
            ("bin/x.luau", "script"),
        ],
    );
    let staged = look(&place, &other).unwrap();
    assert_eq!((staged.plan.files, staged.plan.with.len()), (1, 0));
    add::add(&base, &Script::default(), &staged).unwrap();
    assert!(root.join("mods/Other.dll").is_file() && !root.join("bin").exists());
    assert!(!root.join("mods/readme.txt").exists());
}

#[test]
fn what_jaxe_or_the_mod_order_needs_is_refused() {
    let place = Place::new("add-refused");
    let root = place.root();
    tree(
        &root,
        &[
            ("addons/AddPandaMart/files/mods/panda/shop.dat", "theirs"),
            ("addons/AddPandaMart/version.txt", "1"),
            ("mods/In.dll/x", "a folder"),
            ("mods/file", "a file"),
            ("mods/order.ini", "a.dll=on"),
        ],
    );
    let before = whole(&root);
    let single = |name: &str| picked(&place, name, "x");
    let one = |inner: &'static str| {
        let name = format!("{}.zip", inner.replace(['/', '='], "-"));
        zipped(&place, &name, &[("Ok.dll", "ok"), (inner, "x")])
    };
    for (source, text) in [
        (single("vise-menu.asi"), "addons.add.managed"),
        (single("VISE_core.dll"), "addons.add.managed"),
        (single("xinput1_4.dll"), "addons.add.managed"),
        (single("vicehook.DLL"), "addons.add.managed"),
        (single("Kerosene.asi"), "addons.add.managed"),
        (single("sixm_host.dll"), "addons.add.managed"),
        (one("Kerosene/settings.ini"), "addons.add.managed"),
        (one("sixm/sixm.dll"), "addons.add.managed"),
        (one("order.ini"), "addons.add.managed"),
        (one("plugins/vise-luau.asi"), "addons.add.managed"),
        (single("prone-firing.asi"), "addons.add.catalogue"),
        (single("Protagonist-Swap.dll"), "addons.add.catalogue"),
        (one("panda/SHOP.dat"), "addons.add.catalogue"),
        (single("a=b.dll"), "addons.add.name"),
        (single("a,b.asi"), "addons.add.name"),
        (single("#a.dll"), "addons.add.name"),
        (single(";a.dll"), "addons.add.name"),
        (single(" a.dll"), "addons.add.name"),
        (single("mod.exe"), "addons.add.wrongType"),
        (single("mod.dll.txt"), "addons.add.wrongType"),
        (single("In.dll"), "addons.add.inTheWay"),
        (single("KEROSE~1.ASI"), "addons.add.noFile"),
        (one("PANDA~1/x.dat"), "addons.add.noFile"),
        (one("file/x.txt"), "addons.add.inTheWay"),
        (
            zipped(
                &place,
                "none.zip",
                &[("readme.txt", ""), ("a/x.dll", ""), ("b/y.dll", "")],
            ),
            "addons.add.zipNoMod",
        ),
        (
            picked(&place, "broken.zip", "no zip"),
            "addons.add.zipBroken",
        ),
        (place.pages.dir.join("missing.dll"), "addons.add.noFile"),
        (place.pages.dir.clone(), "addons.add.noFile"),
    ] {
        assert_eq!(why(look(&place, &source)), text, "{}", source.display());
        assert_eq!(whole(&root), before);
    }
    // A name that only breaks the order where the engine loads it.
    assert!(look(&place, &one("inner/a=b,c.dll")).is_ok());
}

#[test]
fn a_zip_that_is_not_what_it_seems_is_refused() {
    let place = Place::new("add-bad-zip");
    let root = place.root();
    let zip = |entries: &[(&str, &str)]| zipped(&place, "bad.zip", entries);
    let outside = zip(&[("Foo.dll", ""), ("../Evil.dll", "")]);
    assert_eq!(why(look(&place, &outside)), "addons.add.zipName");
    let drive = zip(&[("Foo.dll", ""), ("C:/Evil.dll", "")]);
    assert_eq!(why(look(&place, &drive)), "addons.add.zipName");
    let device = zip(&[("Foo.dll", ""), ("Foo/CON.txt", "")]);
    assert_eq!(why(look(&place, &device)), "addons.add.zipName");

    let twice = zip(&[("Foo.dll", "one"), ("Bar.dll", "two")]);
    crate::saves::tests::same_names(&twice, "Foo.dll", "Bar.dll");
    assert_eq!(why(look(&place, &twice)), "addons.add.zipTwice");

    let link = place.pages.dir.join("link.zip");
    let mut made = zip::ZipWriter::new(File::create(&link).unwrap());
    let plain = zip::write::SimpleFileOptions::default();
    made.start_file("Foo.dll", plain).unwrap();
    made.write_all(b"mod").unwrap();
    made.add_symlink("Foo.ini", "../../jaxe.ini", plain)
        .unwrap();
    made.finish().unwrap();
    assert_eq!(why(look(&place, &link)), "addons.add.zipName");

    let large = zip(&[
        ("Foo.dll", &"x".repeat(600 << 10)),
        ("Foo.bin", &"y".repeat(600 << 10)),
    ]);
    assert_eq!(why(look(&place, &large)), "addons.add.tooLarge");
    let many: Vec<String> = (0..101).map(|n| format!("Foo/{n}.txt")).collect();
    let mut many: Vec<(&str, &str)> = many.iter().map(|name| (name.as_str(), "")).collect();
    many.push(("Foo.dll", ""));
    assert_eq!(why(look(&place, &zip(&many))), "addons.add.tooLarge");
    let single = picked(&place, "Big.dll", &"x".repeat((1 << 20) + 1));
    assert_eq!(why(look(&place, &single)), "addons.add.tooLarge");
    assert!(content(&root).is_empty(), "nothing stays in the install");
}

#[test]
fn a_file_that_is_there_is_named_and_replaced_only_with_the_rest() {
    let place = Place::new("add-replace");
    let (root, base) = (place.root(), place.base());
    tree(
        &root,
        &[
            ("mods/Foo.dll", "old mod"),
            ("mods/Foo/data.bin", "old data"),
            ("mods/Foo/mine.txt", "mine"),
            ("mods/order.ini", "# mine\r\nFOO.dll = off, base.dll\r\n"),
            ("bin/mods/foo.DLL", "another"),
            ("shared/mods/Foo.dll", "a third"),
        ],
    );
    let zip = zipped(
        &place,
        "Foo.zip",
        &[
            ("Foo.dll", "new mod"),
            ("Foo/data.bin", "new data"),
            ("Foo/new.txt", "new"),
        ],
    );
    let staged = look(&place, &zip).unwrap();
    let shown = |path: &str| path.split('/').collect::<PathBuf>().display().to_string();
    assert_eq!(
        staged.plan.replaces,
        [shown("mods/Foo/data.bin"), shown("mods/Foo.dll")]
    );
    let elsewhere = [
        root.join("bin").join("mods").join("Foo.dll"),
        root.join("shared").join("mods").join("Foo.dll"),
    ];
    assert_eq!(
        staged.plan.shadows,
        elsewhere.map(|path| path.display().to_string())
    );
    assert_eq!(staged.plan.off, ["Foo.dll"]);

    // Another program was faster: what would be replaced is no longer what was shown.
    let other = root.join("mods/Foo/new.txt");
    fs::write(&other, "theirs").unwrap();
    let before = whole(&root);
    assert_eq!(
        why(add::add(&base, &Script::default(), &staged)),
        "addons.add.changed"
    );
    assert_eq!(whole(&root), before);
    fs::remove_file(&other).unwrap();

    add::add(&base, &Script::default(), &staged).unwrap();
    let now = install(&root);
    assert_eq!(now["mods/Foo.dll"], "new mod");
    assert_eq!(now["mods/Foo/data.bin"], "new data");
    assert_eq!(now["mods/Foo/mine.txt"], "mine");
    assert_eq!(now["bin/mods/foo.DLL"], "another");
    assert_eq!(now.len(), 7, "{now:?}");
    // Mod Order stays the switch, and the file as the player wrote it.
    assert_eq!(
        now["mods/order.ini"],
        "# mine\r\nFOO.dll = off, base.dll\r\n"
    );
    let rules = order::list(&base).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!((rules[0].name.as_str(), rules[0].on), ("FOO.dll", false));
    assert_eq!(
        record(&root)["added"][0]["with"],
        json!(["Foo/data.bin", "Foo/new.txt"])
    );

    // A newer version of the mod keeps what the older one brought.
    let newer = zipped(
        &place,
        "Foo-2.zip",
        &[("foo.dll", "newer"), ("Foo.ini", "settings")],
    );
    let staged = look(&place, &newer).unwrap();
    add::add(&base, &Script::default(), &staged).unwrap();
    let added = record(&root)["added"].clone();
    assert_eq!(added.as_array().unwrap().len(), 1);
    assert_eq!(added[0]["mods"], json!(["foo.dll"]));
    assert_eq!(
        added[0]["with"],
        json!(["Foo.ini", "Foo/data.bin", "Foo/new.txt"])
    );
    // And no other mod may take a file of it.
    let thief = zipped(
        &place,
        "Thief.zip",
        &[("Thief.dll", ""), ("Foo/NEW.txt", "")],
    );
    assert_eq!(why(look(&place, &thief)), "addons.add.owned");
}

#[test]
fn an_add_that_fails_half_way_leaves_nothing() {
    let place = Place::new("add-half");
    let (root, base) = (place.root(), place.base());
    tree(
        &root,
        &[
            ("mods/Zed/held.txt", "old"),
            ("mods/Other.dll", "other"),
            (
                "addons/added-mods.json",
                r#"{"added":[{"mods":["Other.dll"],"with":["Other.ini"]}]}"#,
            ),
        ],
    );
    let zip = zipped(
        &place,
        "Foo.zip",
        &[
            ("Foo.dll", "new"),
            ("Foo/inner/x.txt", "x"),
            ("Zed/held.txt", "new"),
        ],
    );
    let staged = look(&place, &zip).unwrap();
    let before = whole(&root);
    let held = testing::hold(&root.join("mods/Zed"));
    assert_eq!(
        why(add::add(&base, &Script::default(), &staged)),
        "addons.add.notPlaced"
    );
    drop(held);
    assert_eq!(whole(&root), before);
    let left: Vec<_> = fs::read_dir(root.join("mods"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 2, "{left:?}");

    // The same copy can be tried again.
    assert_eq!(add::add(&base, &Script::default(), &staged), Ok(()));
    assert_eq!(install(&root)["mods/Zed/held.txt"], "new");
    assert_eq!(record(&root)["added"].as_array().unwrap().len(), 2);

    // Into an install without a mods folder, which is not left behind either.
    let empty = Place::new("add-half-empty");
    let staged = look(&empty, &zip).unwrap();
    tree(&empty.root(), &[("addons/added-mods.json/x", "in the way")]);
    let done = add::add(&empty.base(), &Script::default(), &staged);
    assert_eq!(why(done), "addons.add.notPlaced");
    assert!(!empty.root().join("mods").exists());
}

#[test]
fn nothing_is_looked_at_or_added_while_the_game_runs() {
    let place = Place::new("add-game");
    let root = place.root();
    let source = picked(&place, "Foo.dll", "mod");
    let staged = look(&place, &source).unwrap();
    let mut base = place.base();
    base.game_open = || true;
    let ui = Script::default();
    assert_eq!(add::add(&base, &ui, &staged).err(), Some(Stop::Cancelled));
    assert_eq!(ui.told(), ["Close the game first."]);
    assert!(!root.join("mods").exists());

    // Nor is a file asked for or copied.
    let ui = Script::default();
    ui.files.lock().unwrap().push(source.clone());
    assert_eq!(add::pick_in(&base, &ui, None).err(), Some(Stop::Cancelled));
    assert_eq!(ui.told(), ["Close the game first."]);
    assert_eq!(ui.files.lock().unwrap().len(), 1, "no dialog was opened");
    assert!(whole(&root).is_empty());

    let test = testing::ctx("add-game-pick");
    let ui = Script::default();
    ui.files.lock().unwrap().push(source.clone());
    let base = super::super::Base::of(&test.ctx);
    assert!(add::pick(&test.ctx, &ui, None).is_ok());
    assert!(base.session().adding.is_some());
    assert!(
        add::pick(&test.ctx, &ui, None).is_err(),
        "nothing was picked"
    );
}

#[test]
fn nothing_is_written_through_a_link() {
    let place = Place::new("add-link");
    let (root, elsewhere) = (place.root(), place.dir.path().join("elsewhere"));
    tree(&elsewhere, &[("kept.txt", "kept")]);
    fs::create_dir_all(root.join("mods")).unwrap();
    testing::link(&elsewhere, &root.join("mods/Foo"));
    let zip = zipped(&place, "Foo.zip", &[("Foo.dll", "mod"), ("Foo/x.txt", "x")]);
    assert_eq!(why(look(&place, &zip)), "addons.add.link");
    assert_eq!(content(&elsewhere).len(), 1);
    testing::unlink(&root.join("mods/Foo"));

    // A link that appears after the look stops the add.
    let staged = look(&place, &zip).unwrap();
    testing::link(&elsewhere, &root.join("mods/Foo"));
    let add = add::add(&place.base(), &Script::default(), &staged);
    assert_eq!(why(add), "addons.add.link");
    assert_eq!(content(&elsewhere).len(), 1);
    assert!(!root.join("mods/Foo.dll").exists());
    testing::unlink(&root.join("mods/Foo"));
    add::add(&place.base(), &Script::default(), &staged).unwrap();
    assert_eq!(content(&elsewhere).len(), 1);

    // Nor is the copy made, or the record written, through `addons` as a link.
    let place = Place::new("add-link-addons");
    let root = place.root();
    fs::create_dir_all(&root).unwrap();
    let _ = fs::remove_dir_all(root.join("addons"));
    testing::link(&elsewhere, &root.join("addons"));
    assert_eq!(why(look(&place, &zip)), "addons.add.link");
    assert_eq!(content(&elsewhere).len(), 1);
    testing::unlink(&root.join("addons"));
}

#[test]
fn a_copy_that_was_changed_after_the_look_is_not_added() {
    let files: Files = &[("Foo.dll", "mod"), ("Foo.ini", "a=1"), ("Foo/x.txt", "x")];
    let copy_of = |root: &Path, name: &str| {
        let addons = fs::read_dir(root.join("addons")).unwrap();
        let dir = addons.flatten().find(|e| e.path().join("x").is_dir());
        dir.unwrap().path().join("x").join(name)
    };
    // What comes with the mod counts as much as the mod.
    for (changed, content) in [("Foo.ini", "a=2"), ("Foo/x.txt", "y"), ("Foo.dll", "mad")] {
        let place = Place::new("add-changed");
        let root = place.root();
        let zip = zipped(&place, "Foo.zip", files);
        let staged = look(&place, &zip).unwrap();
        fs::write(copy_of(&root, changed), content).unwrap();
        let add = add::add(&place.base(), &Script::default(), &staged);
        assert_eq!(why(add), "addons.add.changed", "{changed}");
        assert!(install(&root).is_empty(), "{changed}");
    }
    // One more file, and a folder in the place of a file.
    let place = Place::new("add-changed-names");
    let root = place.root();
    let zip = zipped(&place, "Foo.zip", files);
    let staged = look(&place, &zip).unwrap();
    fs::write(copy_of(&root, "Foo/more.dll"), "more").unwrap();
    let add = add::add(&place.base(), &Script::default(), &staged);
    assert_eq!(why(add), "addons.add.changed");
    fs::remove_file(copy_of(&root, "Foo/more.dll")).unwrap();
    add::add(&place.base(), &Script::default(), &staged).unwrap();
    assert_eq!(
        names(&root),
        ["mods/Foo.dll", "mods/Foo.ini", "mods/Foo/x.txt"]
    );
}

#[test]
fn a_copy_that_a_stopped_launcher_left_goes_after_a_day_and_what_placing_kept_stays() {
    let place = Place::new("add-left");
    let root = place.root();
    let source = picked(&place, "Foo.dll", "mod");
    let staged = look(&place, &source).unwrap();
    // What `place_all` could not put back is kept in such a folder.
    tree(&root, &[("mods/jaxe-package-1-1/old0", "the player's")]);
    let day = Duration::from_secs(24 * 60 * 60);
    let copies = |root: &Path| content(root).len() - whole(root).len();
    super::super::clean_up(
        &place.base(),
        SystemTime::now() + day - Duration::from_secs(60),
    );
    assert_eq!(copies(&root), 1);
    // A launcher that was stopped does not remove its copy itself.
    std::mem::forget(staged);
    super::super::clean_up(
        &place.base(),
        SystemTime::now() + day + Duration::from_secs(60),
    );
    assert_eq!(copies(&root), 0);
    assert_eq!(names(&root), ["mods/jaxe-package-1-1/old0"]);
}

/// A mod with all that can come with it, added from a zip.
fn added_mod(place: &Place) {
    tree(
        &place.root(),
        &[
            ("mods/shared/theirs.txt", "theirs"),
            ("mods/Alone.dll", "alone"),
        ],
    );
    let zip = zipped(
        place,
        "Foo.zip",
        &[
            ("Foo.dll", "mod"),
            ("Foo2.asi", "second"),
            ("Foo.ini", "settings"),
            ("Foo/data.bin", "data"),
            ("shared/mine.txt", "mine"),
        ],
    );
    let staged = look(place, &zip).unwrap();
    add::add(&place.base(), &Script::default(), &staged).unwrap();
}

fn delete_listed(base: &Base, name: &str, answer: usize) -> (Done, Vec<String>) {
    let files = delete::list(base).unwrap();
    let id = files.iter().position(|file| file.ends_with(name)).unwrap();
    let ui = Script::answering(&[Some(answer)]);
    let done = delete::delete_file(base, &ui, &delete::listed(base, id).unwrap());
    (done, ui.told())
}

/// Without what a system without a Recycle Bin renames.
fn left(root: &Path) -> Vec<String> {
    let mut names = names(root);
    names.retain(|name| !name.contains(".recycled"));
    names
}

#[test]
fn deleting_an_added_mod_takes_what_came_with_it() {
    let place = Place::new("add-delete");
    let (root, base) = (place.root(), place.base());
    added_mod(&place);
    // Made by the mod since, in its own folder.
    tree(
        &root,
        &[
            ("mods/Foo/saved.dat", "later"),
            ("mods/Foo.log", "not its own"),
        ],
    );
    let before = content(&root);

    let (done, told) = delete_listed(&base, "Foo.dll", 0);
    assert_eq!(done, Err(Stop::Cancelled), "a No");
    assert_eq!(content(&root), before);
    let mods = root.join("mods");
    let lines = [
        "Move this file to the Recycle Bin? Managed mods may return on Play.".to_owned(),
        mods.join("Foo.dll").display().to_string(),
        "It was added with these, which go with it:".to_owned(),
        mods.join("Foo2.asi").display().to_string(),
        mods.join("Foo").display().to_string(),
        mods.join("Foo.ini").display().to_string(),
        mods.join("shared").join("mine.txt").display().to_string(),
    ];
    assert_eq!(told, [lines.join("\n")]);

    let mut running = base.clone();
    running.game_open = || true;
    assert_eq!(
        delete_listed(&running, "Foo.dll", 1).0,
        Err(Stop::Cancelled)
    );
    assert_eq!(content(&root), before);

    assert_eq!(delete_listed(&base, "Foo.dll", 1).0, Ok(()));
    assert_eq!(
        left(&root),
        ["mods/Alone.dll", "mods/Foo.log", "mods/shared/theirs.txt"]
    );
    assert_eq!(record(&root), json!({ "added": [] }));
    // A mod that was not added from a file goes alone, as before.
    let (done, told) = delete_listed(&base, "Alone.dll", 1);
    assert_eq!((done, told.len()), (Ok(()), 1));
    assert_eq!(told[0].lines().count(), 2);
}

#[test]
fn a_record_that_someone_changed_deletes_nothing_else() {
    let place = Place::new("add-record");
    let (root, base) = (place.root(), place.base());
    let elsewhere = place.dir.path().join("elsewhere");
    tree(
        &root,
        &[
            ("mods/Foo.dll", "mod"),
            ("mods/Kerosene/settings.ini", "jaxe's"),
            ("mods/Kerosene.asi", "jaxe's"),
            ("mods/ViceHook.dll", "jaxe's"),
            ("mods/order.ini", "Foo.dll=on"),
            ("mods/panda/shop.dat", "a community mod's"),
            ("mods/prone-firing.asi", "a community mod's"),
            ("mods/real/file.txt", "a file where a folder is named"),
            ("mods/plugins/vise-luau.asi", "jaxe's, deeper"),
            ("mods/plugins/own.txt", "beside it"),
            ("mods/outer/inner/own.txt", "beside a link"),
            ("addons/AddPandaMart/files/mods/panda/shop.dat", "theirs"),
            ("jaxe.ini", "settings"),
            ("bin/jaxe.exe", "the game"),
        ],
    );
    tree(&elsewhere, &[("kept.txt", "kept")]);
    testing::link(&elsewhere, &root.join("mods/linked"));
    testing::link(&elsewhere, &root.join("mods/Foo.link"));
    testing::link(&elsewhere, &root.join("mods/outer/inner/out"));
    let with = json!([
        "../jaxe.ini",
        "..",
        "",
        "/",
        ".",
        "../bin/",
        "C:/Windows/",
        "\\\\server\\share\\x",
        "Foo/../../bin/jaxe.exe",
        "Kerosene/",
        "Kerosene/settings.ini",
        "kerosene.ASI",
        "ViceHook.dll",
        "order.ini",
        "panda/",
        "panda/shop.dat",
        "linked/kept.txt",
        "linked/",
        "Foo.link",
        "real",
        "real/file.txt/",
        "plugins/",
        "outer/",
        "PRONE-~1.ASI",
        "KEROSE~1/",
    ]);
    let mods = json!([
        "Foo.dll",
        "../bin/jaxe.exe",
        "prone-firing.asi",
        "ViceHook.dll",
        "sub/x.dll",
        "jaxe.ini"
    ]);
    let record = json!({ "added": [{ "mods": mods, "with": with }], "more": 1 });
    fs::write(root.join("addons/added-mods.json"), record.to_string()).unwrap();
    let before = left(&root);
    let (done, told) = delete_listed(&base, "Foo.dll", 1);
    assert_eq!(done, Ok(()));
    // Of all that nothing: not even a link itself, which no add has made.
    assert_eq!(told[0].lines().count(), 2, "{told:?}");
    let mut expected = before.clone();
    expected.retain(|name| name != "mods/Foo.dll");
    assert_eq!(left(&root), expected);
    assert_eq!(content(&elsewhere).len(), 1);
    assert!(
        files::is_link(&root.join("mods/linked")) && files::is_link(&root.join("mods/Foo.link"))
    );
    testing::unlink(&root.join("mods/outer/inner/out"));

    // A record that is no record at all counts as none.
    tree(
        &root,
        &[("mods/Foo.dll", "mod"), ("addons/added-mods.json", "[1, 2")],
    );
    assert!(added::read(&base).is_empty());
    assert_eq!(delete_listed(&base, "Foo.dll", 1).0, Ok(()));
}

#[test]
fn the_window_can_only_confirm_the_copy_it_was_shown() {
    let test = testing::ctx("add-window");
    let root = test.install.root.clone();
    let place = Place::new("add-window-files");
    let source = picked(&place, "Foo.dll", "mod");
    let wait = || {
        while test.jobs.busy() {
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let adding = || {
        super::super::refresh(&test.ctx);
        test.facts()["addons"]["adding"].clone()
    };
    let run = |name: &str, value: Value| action(&test.ctx, name, value);
    assert_eq!(adding(), Value::Null);
    assert_eq!(
        run("addMod", json!({ "id": 1, "sure": true })),
        Err(Refusal::Unknown)
    );

    // Nothing but one file that can be a mod is looked at.
    dropped(&test.ctx, &[source.clone(), source.clone()]);
    dropped(&test.ctx, &[picked(&place, "notes.txt", "")]);
    dropped(&test.ctx, &[]);
    assert!(!test.jobs.busy());
    dropped(&test.ctx, std::slice::from_ref(&source));
    wait();
    let shown = adding();
    assert_eq!(shown["source"], "Foo.dll");
    assert_eq!(shown["mods"][0]["sha256"], sha256(&source).unwrap());
    let id = shown["id"].as_u64().unwrap();
    assert!(
        !shown
            .to_string()
            .contains(&place.pages.dir.display().to_string().replace('\\', "\\\\"))
    );

    for bad in [
        json!({ "id": id }),
        json!({ "id": id, "sure": false }),
        json!({ "id": id + 1, "sure": true }),
        json!({ "id": id, "sure": "yes" }),
        json!({ "path": source, "sure": true }),
        json!(source),
        Value::Null,
    ] {
        assert_eq!(run("addMod", bad.clone()), Err(Refusal::Unknown), "{bad}");
    }
    // A path from the window picks nothing: the dialog of Windows does, and here there is none.
    run("pickMod", json!({ "path": source })).unwrap();
    wait();
    assert!(!root.join("mods").exists());
    assert_eq!(adding()["id"], id);
    // Nor does a file that is dropped while the look at another is open take its place.
    dropped(&test.ctx, &[picked(&place, "Bar.dll", "bar")]);
    wait();
    assert_eq!(adding()["id"], id);

    run("addMod", json!({ "id": id, "sure": true })).unwrap();
    wait();
    assert_eq!(
        fs::read_to_string(root.join("mods/Foo.dll")).unwrap(),
        "mod"
    );
    assert_eq!(adding(), Value::Null);
    assert_eq!(
        run("addMod", json!({ "id": id, "sure": true })),
        Err(Refusal::Unknown)
    );
    let ended = test
        .events()
        .into_iter()
        .rev()
        .find(|(name, news)| name == "job" && news["type"] == "ended");
    assert_eq!(ended.unwrap().1["text"]["key"], "addons.add.done");

    // Closing the dialog throws the copy away.
    dropped(&test.ctx, &[source]);
    wait();
    let id = adding()["id"].as_u64().unwrap();
    run("forgetMod", json!({ "id": id + 1 })).unwrap();
    assert_eq!(adding()["id"], id);
    run("forgetMod", json!({ "id": id })).unwrap();
    assert_eq!(adding(), Value::Null);
}

/// Adds a zip with these files.
fn add_zip(place: &Place, name: &str, files: Files) -> Done {
    let staged = look(place, &zipped(place, name, files))?;
    add::add(&place.base(), &Script::default(), &staged)
}

const A: Files = &[("A.asi", "a"), ("common.dll", "1"), ("A.ini", "a's")];
const B: Files = &[("B.asi", "b"), ("common.dll", "2"), ("B.ini", "b's")];

#[test]
fn mods_that_share_a_file_stay_two_mods() {
    let place = Place::new("add-shared");
    let (root, base) = (place.root(), place.base());
    add_zip(&place, "A.zip", A).unwrap();
    let staged = look(&place, &zipped(&place, "B.zip", B)).unwrap();
    let both = ("common.dll".to_owned(), "A.asi".to_owned());
    assert_eq!(staged.plan.shared, [both]);
    assert_eq!(staged.plan.replaces.len(), 1);
    add::add(&base, &Script::default(), &staged).unwrap();
    assert_eq!(record(&root)["added"].as_array().unwrap().len(), 2);

    // B goes alone: what A came with stays, and so does the file both have.
    let (done, told) = delete_listed(&base, "B.asi", 1);
    assert_eq!(done, Ok(()));
    let gone = |name: &str| told[0].contains(&root.join("mods").join(name).display().to_string());
    assert!(gone("B.ini"), "{told:?}");
    assert!(!gone("common.dll") && !gone("A.asi") && !gone("A.ini"));
    assert_eq!(left(&root), ["mods/A.asi", "mods/A.ini", "mods/common.dll"]);
    // Now it is A's alone.
    assert_eq!(delete_listed(&base, "A.asi", 1).0, Ok(()));
    assert!(left(&root).is_empty());

    // The shared file itself goes without either mod, and the question names both.
    add_zip(&place, "A.zip", A).unwrap();
    add_zip(&place, "B.zip", B).unwrap();
    let (done, told) = delete_listed(&base, "common.dll", 1);
    assert_eq!(done, Ok(()));
    assert!(
        told[0].contains("A.asi") && told[0].contains("B.asi"),
        "{told:?}"
    );
    assert_eq!(
        left(&root),
        ["mods/A.asi", "mods/A.ini", "mods/B.asi", "mods/B.ini"]
    );
    assert_eq!(delete_listed(&base, "A.asi", 1).0, Ok(()));
    assert_eq!(left(&root), ["mods/B.asi", "mods/B.ini"]);
}

#[test]
fn a_mod_does_not_take_the_other_files_of_one_it_shares_a_file_with() {
    let place = Place::new("add-shared-take");
    let root = place.root();
    add_zip(&place, "A.zip", A).unwrap();
    let thief = add_zip(
        &place,
        "B.zip",
        &[("B.asi", "b"), ("common.dll", "2"), ("a.INI", "b's")],
    );
    assert_eq!(why(thief), "addons.add.owned");
    assert_eq!(install(&root)["mods/A.ini"], "a's");
    // The mod to delete first is the one of its own, not the file that others have too.
    let other = Place::new("add-shared-named");
    add_zip(
        &other,
        "Z.zip",
        &[("z.asi", "z"), ("common.dll", "1"), ("z.ini", "")],
    )
    .unwrap();
    add_zip(&other, "B.zip", B).unwrap();
    let Err(Stop::Failed(lines)) = add_zip(&other, "C.zip", &[("C.asi", "c"), ("z.ini", "")])
    else {
        panic!("it was added")
    };
    let said = lines[0].english();
    assert!(
        said.contains("z.asi") && !said.contains("common.dll"),
        "{said}"
    );
    // The same mod once more may replace all of its own.
    add_zip(
        &place,
        "A.zip",
        &[("A.asi", "a2"), ("common.dll", "3"), ("A.ini", "new")],
    )
    .unwrap();
    assert_eq!(install(&root)["mods/A.ini"], "new");
    assert_eq!(record(&root)["added"].as_array().unwrap().len(), 1);
}

#[test]
fn a_mod_that_is_gone_keeps_its_files_from_no_other() {
    let place = Place::new("add-stale");
    let root = place.root();
    let foo: Files = &[("Foo.dll", "foo"), ("shared.ini", "foo's")];
    let bar: Files = &[("Bar.dll", "bar"), ("shared.ini", "bar's")];
    add_zip(&place, "Foo.zip", foo).unwrap();
    assert_eq!(why(add_zip(&place, "Bar.zip", bar)), "addons.add.owned");
    // As Delete Mod of the PowerShell launcher or the Explorer does it.
    fs::remove_file(root.join("mods/Foo.dll")).unwrap();
    add_zip(&place, "Bar.zip", bar).unwrap();
    assert_eq!(install(&root)["mods/shared.ini"], "bar's");
    let added = record(&root)["added"].clone();
    assert_eq!(added.as_array().unwrap().len(), 1);
    assert_eq!(added[0]["mods"], json!(["Bar.dll"]));

    // Nor does a file that another mod has too keep an entry whose own mod is gone.
    let place = Place::new("add-stale-shared");
    add_zip(&place, "A.zip", A).unwrap();
    add_zip(&place, "B.zip", B).unwrap();
    fs::remove_file(place.root().join("mods/A.asi")).unwrap();
    let c: Files = &[("C.asi", "c"), ("A.ini", "c's")];
    add_zip(&place, "C.zip", c).unwrap();
    assert_eq!(record(&place.root())["added"].as_array().unwrap().len(), 2);
}

#[test]
fn a_name_with_letters_that_cannot_be_seen_is_refused() {
    let place = Place::new("add-hidden");
    let root = place.root();
    // The first reads as `Fooexe.dll` in a window that follows it.
    for hidden in ['\u{202e}', '\u{200b}', '\u{feff}'] {
        let single = picked(&place, &format!("Foo{hidden}lld.dll"), "mod");
        assert_eq!(why(look(&place, &single)), "addons.add.hidden");
        let inside = format!("Foo/read{hidden}me.txt");
        let zip = zipped(&place, "hidden.zip", &[("Foo.dll", "mod"), (&inside, "x")]);
        assert_eq!(why(look(&place, &zip)), "addons.add.hidden");
        let named = zipped(&place, &format!("F{hidden}oo.zip"), &[("Foo.dll", "mod")]);
        assert_eq!(why(look(&place, &named)), "addons.add.hidden");
    }
    assert!(whole(&root).is_empty());
    // What the file says of itself is shown without them.
    assert_eq!(add::tidy(" My\u{202e}\u{200b}\u{7} Mod "), "My Mod");
    // Letters of any language are fine.
    assert!(look(&place, &picked(&place, "Größe 車.dll", "mod")).is_ok());
}

#[test]
fn a_record_that_cannot_be_read_is_kept_beside_the_new_one() {
    let place = Place::new("add-damaged");
    let root = place.root();
    let copies = |root: &Path| {
        let files = whole(root).into_iter();
        let is_copy = |name: &str| name.starts_with("addons/added-mods-damaged-");
        let files = files.filter(|(name, _)| is_copy(name));
        files.map(|(_, text)| text).collect::<Vec<_>>()
    };
    tree(&root, &[("addons/added-mods.json", "{\"added\": [oh")]);
    add_zip(&place, "A.zip", A).unwrap();
    assert_eq!(copies(&root), ["{\"added\": [oh"]);
    assert_eq!(record(&root)["added"].as_array().unwrap().len(), 1);
    // A good one is not copied.
    add_zip(&place, "B.zip", B).unwrap();
    assert_eq!(copies(&root).len(), 1);
}

#[test]
fn the_quick_save_mod_of_jaxe_is_left_alone() {
    let place = Place::new("add-quicksave");
    let (root, base) = (place.root(), place.base());
    let own = picked(&place, "QuickSave.dll", "mine");
    assert_eq!(why(look(&place, &own)), "addons.add.managed");
    let named = r#"{"added":[{"mods":["Foo.dll","quicksave.dll"],"with":["quicksave.dll"]}]}"#;
    tree(
        &root,
        &[
            ("mods/quicksave.dll", "jaxe's"),
            ("mods/Foo.dll", "mod"),
            ("addons/added-mods.json", named),
        ],
    );
    assert_eq!(delete_listed(&base, "Foo.dll", 1).0, Ok(()));
    assert_eq!(left(&root), ["mods/quicksave.dll"]);
}

#[test]
fn a_zip_with_endless_folders_or_the_same_name_in_two_cases_is_refused() {
    let place = Place::new("add-deep");
    let deep = |levels: usize| "a/".repeat(levels) + "x.txt";
    let zip = |name: &str| zipped(&place, "deep.zip", &[("Foo.dll", "mod"), (name, "x")]);
    assert_eq!(why(look(&place, &zip(&deep(15_000)))), "addons.add.zipDeep");
    assert_eq!(why(look(&place, &zip(&deep(33)))), "addons.add.zipDeep");
    assert!(look(&place, &zip(&deep(32))).is_ok());
    assert_eq!(why(look(&place, &zip("foo.DLL"))), "addons.add.zipTwice");
}

#[test]
fn a_cancel_ends_a_look_and_leaves_nothing() {
    let place = Place::new("add-cancel");
    let many: Vec<String> = (0..50).map(|n| format!("Foo/{n}.txt")).collect();
    let mut many: Vec<(&str, &str)> = many.iter().map(|name| (name.as_str(), "x")).collect();
    many.push(("Foo.dll", "mod"));
    let zip = zipped(&place, "Foo.zip", &many);
    // Given up at every point at which the look asks.
    let mut points = 0;
    loop {
        let ui = Patience::new(points);
        match add::stage_within(&place.base(), &ui, &zip, LIMITS) {
            Err(stop) => assert_eq!(stop, Stop::Cancelled, "{points}"),
            Ok(_) => break,
        }
        assert!(content(&place.root()).is_empty(), "{points}");
        points += 1;
    }
    // While it unpacks and while it hashes, not only between the two.
    assert!(points > 2 * 51, "{points}");
}

/// Somebody who gives up after so many looks at the progress.
struct Patience(Script, std::sync::atomic::AtomicUsize);

impl Patience {
    fn new(looks: usize) -> Self {
        Self(Script::default(), looks.into())
    }
}

impl Ui for Patience {
    fn step(&self, step: Text, part: Option<f64>) {
        self.0.step(step, part);
    }
    fn ask(&self, question: Question) -> Option<usize> {
        self.0.ask(question)
    }
    fn toast(&self, glyph: &'static str, text: Text) {
        self.0.toast(glyph, text);
    }
    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        self.0.pick(pick)
    }
    fn cancelled(&self) -> bool {
        let less = |left: usize| left.checked_sub(1);
        let order = std::sync::atomic::Ordering::Relaxed;
        self.1.fetch_update(order, order, less).is_err()
    }
    fn carry_on(&self) {}
}

#[cfg(windows)]
#[test]
fn the_version_and_the_product_are_read_from_the_file() {
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
    let (version, product) = add::version_info(&system.join("System32").join("kernel32.dll"));
    let parts: Vec<_> = version.split('.').collect();
    assert!(
        parts.len() == 4 && parts.iter().all(|part| part.parse::<u32>().is_ok()),
        "{version}"
    );
    assert!(product.contains("Windows"), "{product}");
    let place = Place::new("add-version");
    let none = picked(&place, "none.dll", "MZ no resource");
    assert_eq!(add::version_info(&none), (String::new(), String::new()));
}

#[test]
fn a_file_over_the_window_is_told_apart_before_and_after_the_drop() {
    let test = testing::ctx("add-drag");
    let place = Place::new("add-drag-files");
    let source = picked(&place, "Foo.ZIP", "no zip");
    let text = picked(&place, "notes.txt", "");
    let shown = || test.facts()["drag"].clone();
    let is = |what: &str, dropped: bool| json!({ "what": what, "dropped": dropped });

    dragged(&test.ctx, std::slice::from_ref(&source));
    assert_eq!(shown(), is("mod", false));
    dragged(&test.ctx, &[]);
    assert_eq!(shown(), Value::Null);
    dragged(&test.ctx, std::slice::from_ref(&text));
    assert_eq!(shown(), is("other", false));
    dropped(&test.ctx, &[text]);
    assert_eq!(shown(), is("other", true));
    dropped(&test.ctx, &[source.clone(), source.clone()]);
    assert_eq!(shown(), is("several", true));
    assert!(!test.jobs.busy());

    // While a job runs a drop does nothing, and says so.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let hold = move |_: &Arc<Ctx>, _: &dyn Ui| {
        let _ = wait.recv();
        Ok(None)
    };
    job::start(&test.ctx, "test.hold", hold).unwrap();
    dragged(&test.ctx, std::slice::from_ref(&source));
    assert_eq!(shown(), is("busy", false));
    dropped(&test.ctx, std::slice::from_ref(&source));
    assert_eq!(shown(), is("busy", true));
    go.send(()).unwrap();
    while test.jobs.busy() {
        std::thread::sleep(Duration::from_millis(5));
    }

    // The sign goes when the look at the file begins.
    dragged(&test.ctx, std::slice::from_ref(&source));
    dropped(&test.ctx, &[source]);
    assert_eq!(shown(), Value::Null);
    let told = format!("{:?}", test.events());
    assert!(told.contains("addons.pickMod"));
    assert!(!told.contains("notes.txt") && !told.contains("Foo.ZIP"));
}

#[cfg(windows)]
#[test]
fn download_marker_survives_local_mod_install() {
    let place = Place::new("marked-mod");
    check_marked_mod(&place, &picked(&place, "one.asi", "inert"));
}

#[cfg(windows)]
#[test]
fn download_marker_survives_zipped_mod_install() {
    let place = Place::new("marked-mod-zip");
    check_marked_mod(&place, &zipped(&place, "mods.zip", &[("two.dll", "inert")]));
}

#[cfg(windows)]
fn check_marked_mod(place: &Place, path: &Path) {
    use testing::marker;
    marker::mark(path);
    let staged = look(place, path).unwrap();
    add::add(&place.base(), &Script::default(), &staged).unwrap();
    marker::check(path);
    marker::check(&place.base().mods().join(&staged.plan.mods[0].name));
}
