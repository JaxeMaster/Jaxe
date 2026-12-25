//! What goes wrong while mods are deleted. `parity` has the rest.

use std::cell::Cell;

use serde_json::{Value, json};

use super::super::{action, catalog, delete, refresh, turn_off};
#[cfg(unix)]
use super::faults::hold;
use super::faults::mod_in_game;
use super::*;
use crate::actions::Refusal;
use crate::testing;
use crate::ui::{Script, Stop};

/// Deletes ViceNet with a Yes. Whether its switch was turned off, and how it ended.
fn delete_net(base: &Base) -> (bool, Done) {
    let mut off = false;
    let turn_off = || {
        off = true;
        Ok(())
    };
    let m = catalog::find("AddViceNet").unwrap();
    let done = delete::delete_mod(base, &Script::answering(&[Some(1)]), m, turn_off);
    (off, done)
}

fn failed(lines: &[text::Text]) -> Done {
    Err(Stop::Failed(lines.to_vec()))
}

#[test]
fn a_mod_with_files_that_may_not_be_written_to_is_deleted_with_all_that_belongs_to_it() {
    let place = Place::new("delete-read-only");
    let root = place.root();
    mod_in_game(&root);
    let dir = root.join("addons").join("AddViceNet");
    tree(
        &dir,
        &[
            ("files.old/x", "left by an update"),
            ("files.json", "{}"),
            ("checked.txt", ""),
        ],
    );
    for file in ["addons/AddViceNet/files", "."].map(|at| root.join(at)) {
        let file = file.join("bin").join("plugins").join("ViceNet.asi");
        let mut now = fs::metadata(&file).unwrap().permissions();
        now.set_readonly(true);
        fs::set_permissions(&file, now).unwrap();
    }
    assert_eq!(delete_net(&place.base()), (true, Ok(())));
    assert!(content(&root.join("bin")).is_empty());
    assert!(!dir.join("files.json").exists());
    let mut left: Vec<_> = content(&dir).into_keys().collect();
    // Where the system has no Recycle Bin that Jaxe knows, the folder is renamed.
    left.retain(|name| !name.starts_with("files.recycled/"));
    assert!(left.is_empty(), "{left:?}");
}

#[cfg(unix)]
#[test]
fn a_mod_that_cannot_be_deleted_whole_can_be_deleted_again() {
    let place = Place::new("delete-half");
    let root = place.root();
    mod_in_game(&root);
    tree(
        &root,
        &[
            ("addons/AddViceNet/files/mods/net/x", "x"),
            ("mods/net/x", "x"),
        ],
    );
    let (base, m) = (place.base(), catalog::find("AddViceNet").unwrap());
    let dir = root.join("addons").join("AddViceNet");

    // One of its files in the game is open.
    hold(&root.join("bin/plugins"), true);
    let refused = failed(&[text!("addons.notRemoved", &m.name)]);
    assert_eq!(delete_net(&base), (true, refused));
    hold(&root.join("bin/plugins"), false);
    assert_eq!(catalog::version(&base, m), "1.0");
    assert!(!root.join("mods/net/x").exists());

    // Now it is out of the game, but the Recycle Bin does not take its files.
    hold(&dir, true);
    let files = dir.join("files");
    let refused = [
        text!("addons.notRecycled"),
        text!("addons.file", &files.display()),
    ];
    assert_eq!(delete_net(&base), (true, failed(&refused)));
    hold(&dir, false);
    assert_eq!(catalog::version(&base, m), "1.0");
    assert_eq!(content(&files).len(), 2);

    assert_eq!(delete_net(&base), (true, Ok(())));
    assert!(!catalog::is_there(&base, m) && !files.exists());
}

#[test]
fn deleting_a_mod_turns_its_switch_off_and_no_other() {
    let test = testing::ctx("delete-settings");
    let root = test.install.root.clone();
    mod_in_game(&root);
    test.file("jaxe/jaxe.ini", "AddViceNet=On\r\nAddGarage=On\r\n");
    test.store.load();
    let m = catalog::find("AddViceNet").unwrap();
    let base = Base::testing(&root, Arc::new(Pages::default()));
    let ui = Script::answering(&[Some(1)]);
    let off = || turn_off(&test.ctx, m);
    assert_eq!(delete::delete_mod(&base, &ui, m, off), Ok(()));
    test.store.load();
    let now = test.settings();
    assert!(!now.on("AddViceNet") && now.on("AddGarage"));
    refresh(&test.ctx);
    let shown = test.facts()["addons"]["mods"].clone();
    let gone = json!({ "key": "AddViceNet", "version": "", "there": false, "out": null });
    assert_eq!(shown.as_array().unwrap().last(), Some(&gone));
}

#[test]
fn a_mod_stays_as_it_is_when_its_switch_cannot_be_turned_off() {
    let place = Place::new("delete-switch");
    mod_in_game(&place.root());
    let before = content(&place.root());
    let m = catalog::find("AddViceNet").unwrap();
    let ui = Script::answering(&[Some(1)]);
    let full = || Err(text!("app.saveFailed").into());
    let done = delete::delete_mod(&place.base(), &ui, m, full);
    assert_eq!(done, failed(&[text!("app.saveFailed")]));
    assert_eq!(content(&place.root()), before);
}

#[test]
fn nothing_is_deleted_when_the_game_starts_during_the_question() {
    thread_local!(static LOOKS: Cell<u32> = const { Cell::new(0) });
    let place = Place::new("delete-game");
    mod_in_game(&place.root());
    let before = content(&place.root());
    let mut base = place.base();
    base.game_open = || LOOKS.replace(LOOKS.get() + 1) > 0;
    // The script says nothing here, which looks as if the button were broken.
    let ui = Script::answering(&[Some(1)]);
    let m = catalog::find("AddViceNet").unwrap();
    let done = delete::delete_mod(&base, &ui, m, || panic!("turned off"));
    assert_eq!(done, Err(Stop::Cancelled));
    assert_eq!(ui.told().last().unwrap(), "Close the game first.");
    assert_eq!(content(&place.root()), before);
}

#[cfg(unix)]
#[test]
fn the_files_of_a_mod_that_the_player_keeps_elsewhere_are_not_followed() {
    let place = Place::new("delete-link");
    let root = place.root();
    mod_in_game(&root);
    let (files, elsewhere) = (root.join("addons/AddViceNet/files"), root.join("elsewhere"));
    fs::rename(&files, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &files).unwrap();
    assert_eq!(delete_net(&place.base()), (true, Ok(())));
    assert!(!files::is_link(&files) && !root.join("bin/plugins/ViceNet.asi").exists());
    assert_eq!(content(&elsewhere)["bin/plugins/ViceNet.asi"], "net 1");
}

#[test]
fn a_file_that_is_no_longer_what_was_listed_is_left_alone() {
    let place = Place::new("delete-file");
    let root = place.root();
    tree(
        &root,
        &[
            ("mods/a.dll", "a"),
            ("mods/b.asi", "b"),
            ("mods/c.asi", "c"),
        ],
    );
    let base = place.base();
    assert_eq!(delete::listed(&base, 0), None, "nothing was listed");
    assert_eq!(delete::list(&base).unwrap().len(), 3);
    let [a, b, c] = [0, 1, 2].map(|id| delete::listed(&base, id).unwrap());
    assert_eq!(delete::listed(&base, 3), None);

    fs::remove_file(&a).unwrap();
    fs::remove_file(&b).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(b.join("mine"), "mine").unwrap();
    let yes = |file: &Path| delete::delete_file(&base, &Script::answering(&[Some(1)]), file);
    let changed = |file: &Path| {
        failed(&[
            text!("addons.fileChanged"),
            text!("addons.file", &file.display()),
        ])
    };
    assert_eq!(yes(&a), changed(&a));
    assert_eq!(yes(&b), changed(&b));
    #[cfg(unix)]
    {
        let own = root.join("own.dll");
        fs::rename(&c, &own).unwrap();
        std::os::unix::fs::symlink(&own, &c).unwrap();
        assert_eq!(yes(&c), changed(&c));
        assert!(files::is_link(&c));
        fs::remove_file(&c).unwrap();
        fs::rename(&own, &c).unwrap();
    }
    assert_eq!(fs::read_to_string(b.join("mine")).unwrap(), "mine");

    let mut now = fs::metadata(&c).unwrap().permissions();
    now.set_readonly(true);
    fs::set_permissions(&c, now).unwrap();
    assert_eq!(yes(&c), Ok(()));
    assert!(!c.exists());
}

#[test]
fn a_file_in_use_stays_and_can_be_deleted_later() {
    let place = Place::new("delete-held");
    let root = place.root();
    tree(&root, &[("mods/a.dll", "a")]);
    let base = place.base();
    delete::list(&base).unwrap();
    let file = delete::listed(&base, 0).unwrap();
    let yes = || delete::delete_file(&base, &Script::answering(&[Some(1)]), &file);
    // Windows shows a message of its own for a file that is open, which nobody could close in a test.
    #[cfg(unix)]
    {
        hold(&root.join("mods"), true);
        let refused = [
            text!("addons.notRecycled"),
            text!("addons.file", &file.display()),
        ];
        assert_eq!(yes(), failed(&refused));
        hold(&root.join("mods"), false);
        assert_eq!(fs::read_to_string(&file).unwrap(), "a");
    }
    assert_eq!(yes(), Ok(()));
    assert!(!file.exists());
}

#[test]
fn the_window_names_a_file_by_its_place_in_the_list_only() {
    let test = testing::ctx("addons-files");
    let root = test.install.root.clone();
    let delete = |value: Value| action(&test.ctx, "deleteFile", value);
    assert_eq!(delete(json!({ "id": 0 })), Err(Refusal::Unknown));
    tree(&root, &[("mods/a.dll", "a")]);
    let listed = action(&test.ctx, "files", Value::Null).unwrap();
    let shown = root.join("mods").join("a.dll").display().to_string();
    assert_eq!(listed, json!([shown]));
    for bad in [
        json!({ "id": 1 }),
        json!({ "id": -1 }),
        json!({ "id": shown }),
        json!({ "path": shown }),
        json!(shown),
        Value::Null,
    ] {
        assert_eq!(delete(bad.clone()), Err(Refusal::Unknown), "{bad}");
    }
    assert!(root.join("mods").join("a.dll").exists());
}
