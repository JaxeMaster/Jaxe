//! Links and junctions in the player's own saves. One that leads to a drive that is not there now is never passed over
//! as if nothing were there: a copy without what it shows is not whole.

use super::*;

/// A story slot, a version of it, the folder of the account, all saves, and the storage.
fn parts(world: &World) -> Vec<PathBuf> {
    let account = account_in(&world.place.saves());
    vec![
        account.join("SARC0001~f3a9"),
        account.join("SARC0001~f3a9/v3"),
        account,
        world.place.saves(),
        world.place.here().join("storage"),
    ]
}

/// Moves a part of the saves to another drive with a link in its place, and takes the drive away.
fn unplugged(world: &World, part: &Path) {
    let drive = world.test.dir().join("drive");
    fs::create_dir_all(&drive).unwrap();
    fs::rename(part, drive.join("part")).unwrap();
    link(&drive.join("part"), part);
    fs::rename(&drive, world.test.dir().join("unplugged")).unwrap();
}

fn plug_in(world: &World) {
    let [away, drive] = ["unplugged", "drive"].map(|name| world.test.dir().join(name));
    fs::rename(away, drive).unwrap();
}

fn unreachable<T: std::fmt::Debug>(result: Done<T>) {
    let Err(Stop::Failed(lines)) = result else {
        panic!("{result:?}")
    };
    assert_eq!(lines[0].key, "saves.unreachable");
}

#[test]
fn a_backup_without_what_a_dead_link_shows_is_not_made_and_no_older_one_goes() {
    for at in 0..5 {
        let world = World::new("dead-backup");
        for _ in 0..3 {
            backup_before_start(&world.test).unwrap();
        }
        let good = content(&world.place.auto());
        let part = &parts(&world)[at];
        unplugged(&world, part);
        for _ in 0..4 {
            unreachable(backup_before_start(&world.test));
            assert!(content(&world.place.auto()) == good, "{part:?}");
        }
        // With the drive back all of it is in the next one.
        plug_in(&world);
        backup_before_start(&world.test).unwrap();
        let newest = &sources::backups(&world.place)[0].path;
        let whole = content(newest.parent().unwrap());
        assert!(good.keys().any(|name| name.ends_with("v3/0")));
        assert!(whole.keys().any(|name| name.ends_with("v3/0")));
        assert_eq!(whole["storage/state"].as_deref(), Some(&b"mine"[..]));
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_cannot_be_looked_at_fails_the_backup_too() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("shut-backup");
    unplugged(&world, &parts(&world)[0]);
    plug_in(&world);
    let drive = world.test.dir().join("drive");
    fs::set_permissions(&drive, fs::Permissions::from_mode(0o0)).unwrap();
    let result = backup_before_start(&world.test);
    fs::set_permissions(&drive, fs::Permissions::from_mode(0o755)).unwrap();
    unreachable(result);
    assert_eq!(sources::backups(&world.place).len(), 0);
}

#[test]
fn saves_behind_a_dead_link_are_not_taken_for_none() {
    for at in [0, 2, 3] {
        let world = World::new("dead-none");
        let start = world.test.dir().join("jaxe/saves");
        fs::create_dir_all(&start).unwrap();
        zip_of(&world.other, &start.join("start.zip"));
        let legacy = world.test.dir().join("jaxe/data").join(TITLE);
        slot(&account_in(&legacy.join("saves")), "SARC0007", 1, "older");
        // Only the slot that is on the drive.
        let account = account_in(&world.place.saves());
        fs::remove_dir_all(account.join("Player~f3a9")).unwrap();
        unplugged(&world, &parts(&world)[at]);
        assert!(slots::has_saves(&world.place.saves()).unwrap());
        initialize_title(&world.test, TITLE).unwrap();
        install_bundled(&world.test).unwrap();
        assert_eq!(world.backups(), Vec::<PathBuf>::new());
        plug_in(&world);
        let there = fs::read(account.join("SARC0001~f3a9/v3/0")).unwrap();
        assert_eq!(there, b"my story");
    }
}

#[test]
fn an_older_installs_data_with_a_dead_link_waits_until_the_drive_is_back() {
    for at in [0, 1, 2, 4] {
        for settings in [false, true] {
            let world = World::new("dead-migrate");
            let here = world.place.here();
            let legacy = world.test.dir().join("jaxe/data").join(TITLE);
            unplugged(&world, &parts(&world)[at]);
            fs::create_dir_all(legacy.parent().unwrap()).unwrap();
            fs::rename(&here, &legacy).unwrap();
            if settings {
                put(here.join("settings.ini"), "shared");
            }
            unreachable(migrate::bring(&legacy, &here));
            assert!(!here.join("saves").exists());
            plug_in(&world);
            migrate::bring(&legacy, &here).unwrap();
            let now = content(&here);
            assert!(now.keys().any(|name| name.ends_with("SARC0001~f3a9/v3/0")));
            assert_eq!(now["storage/state"].as_deref(), Some(&b"mine"[..]));
        }
    }
}

#[test]
fn a_restore_or_an_import_never_leaves_out_what_a_dead_link_shows() {
    for at in 0..5 {
        let world = World::new("dead-import");
        let part = parts(&world)[at].clone();
        // The saves of somebody else must not come in place of the ones that cannot be reached.
        let somebody = world.place.saves().join("0009000000000002/x");
        slot(&somebody, "SARC0003", 1, "somebody");
        unplugged(&world, &part);
        let from = world.test.dir().join("from");
        fs::rename(world.place.here(), &from).unwrap();
        slot(&account_in(&world.place.saves()), "SARC0005", 1, "now");
        let before = world.mine();
        for restore in [false, true] {
            let result = import::import(&world.place, &from, restore, &Console).map(|_| ());
            assert!(result.is_err(), "{part:?} {restore}");
            assert_eq!(world.mine(), before);
            assert_eq!(world.leftovers(), Vec::<String>::new());
        }
    }
}

#[test]
fn a_dead_link_does_not_make_an_import_take_other_saves() {
    let world = World::new("dead-first");
    let before = world.mine();
    let install = world.test.dir().join("install");
    let [first, second] = ["bin/data", "data"].map(|data| install.join(data).join(TITLE));
    fs::create_dir_all(&first).unwrap();
    link(&world.test.dir().join("unplugged"), &first.join("saves"));
    slot(&account_in(&second.join("saves")), "SARC0008", 1, "other");
    let program = install.join("bin/jaxe.exe");
    put(program.clone(), "");
    // Beside the program, and in a folder that holds two.
    let folder = world.test.dir().join("folder");
    fs::create_dir_all(folder.join("data").join(TITLE)).unwrap();
    let dead = folder.join("data").join(TITLE).join("saves");
    link(&world.test.dir().join("unplugged"), &dead);
    slot(
        &account_in(&folder.join(TITLE).join("saves")),
        "SARC0008",
        1,
        "other",
    );
    for from in [program, folder] {
        assert!(
            import::import(&world.place, &from, false, &Console).is_err(),
            "{from:?}"
        );
        assert_eq!(world.mine(), before);
    }
}

#[test]
fn a_linked_storage_that_is_replaced_stays_where_it_is() {
    let world = World::new("linked-storage");
    let before = world.mine();
    unplugged(&world, &world.place.here().join("storage"));
    plug_in(&world);
    world.import(false, &Console).unwrap();
    let real = world.test.dir().join("drive/part/state");
    assert_eq!(fs::read(real).unwrap(), b"mine");
    let kept = content(&world.backups()[0]);
    for part in ["saves/", "storage/"] {
        assert_eq!(only(&kept, part), only(&before, part));
    }
}

#[test]
fn a_copied_profile_refuses_dead_links() {
    for at in 0..4 {
        let world = World::new("dead-profile");
        unplugged(&world, &parts(&world)[at]);
        let install = &world.test.install;
        let result = profiles::create(install, "Second", Some(&world.place), &Console);
        assert_eq!(result, Err(text!("saves.linked").into()));
        assert_eq!(profiles::all(install).unwrap().len(), 1);
    }
}

#[test]
fn an_export_passes_linked_saves_but_no_link_in_them_and_no_linked_storage() {
    for (at, dead) in [
        (0, true),
        (0, false),
        (1, false),
        (2, false),
        (4, true),
        (4, false),
    ] {
        let world = World::new("linked-export");
        let zip = world.test.dir().join("out.zip");
        unplugged(&world, &parts(&world)[at]);
        if !dead {
            plug_in(&world);
        }
        assert!(
            portable::export(&world.place, &zip, &Console).is_err(),
            "{at}"
        );
        assert!(!zip.exists());
    }
    // As in the script: the folder with the accounts may be anywhere.
    let world = World::new("linked-export-saves");
    let before = world.mine();
    let zip = world.test.dir().join("out.zip");
    unplugged(&world, &world.place.saves());
    plug_in(&world);
    portable::export(&world.place, &zip, &Console).unwrap();
    let world = World::new("linked-export-back");
    slot(&account_in(&world.place.saves()), "SARC0001", 9, "newer");
    import::import(&world.place, &zip, true, &Console).unwrap();
    for part in ["saves/", "storage/"] {
        assert_eq!(only(&world.mine(), part), only(&before, part));
    }
}

#[cfg(unix)]
#[test]
fn links_in_a_save_from_elsewhere_are_refused_and_own_ones_are_backed_up() {
    use std::os::unix::fs::symlink;
    let secret = |world: &World| {
        put(world.test.dir().join("secret/0"), "secret");
        world.test.dir().join("secret")
    };
    type Tamper = fn(&World, &Path);
    let tampers: [Tamper; 5] = [
        |world, to| {
            symlink(
                to,
                account_in(&world.other.join("saves")).join("SARC0009~x"),
            )
            .unwrap()
        },
        |world, to| {
            let slot = account_in(&world.other.join("saves")).join("SARC0002~f3a9");
            symlink(to, slot.join("v2")).unwrap();
        },
        |world, to| symlink(to.join("0"), world.other.join("storage/x")).unwrap(),
        |world, to| {
            fs::remove_dir_all(world.other.join("storage")).unwrap();
            symlink(to, world.other.join("storage")).unwrap();
        },
        |world, to| {
            // Loose slots, and one more that is only linked.
            let account = account_in(&world.other.join("saves"));
            fs::rename(
                account.join("SARC0002~f3a9"),
                world.other.join("SARC0002~f3a9"),
            )
            .unwrap();
            fs::remove_dir_all(world.other.join("saves")).unwrap();
            symlink(to, world.other.join("more")).unwrap();
        },
    ];
    for tamper in tampers {
        let world = World::new("links");
        let before = world.mine();
        tamper(&world, &secret(&world));
        assert_eq!(
            world.import(false, &Console),
            Err(text!("saves.linked").into())
        );
        assert_eq!(world.mine(), before);
        assert_eq!(world.leftovers(), Vec::<String>::new());
    }

    // The engine reads versions that are links, so a backup has what they show.
    let world = World::new("own-links");
    let shared = world.test.dir().join("shared");
    let slot_folder = account_in(&world.place.saves()).join("SARC0001~f3a9");
    fs::rename(slot_folder.join("v3"), &shared).unwrap();
    symlink(&shared, slot_folder.join("v3")).unwrap();
    backup::before_start(&world.place).unwrap();
    let made = &sources::backups(&world.place)[0];
    let copy = account_in(&made.path).join("SARC0001~f3a9/v3");
    assert!(!crate::files::is_link(&copy));
    assert_eq!(fs::read(copy.join("0")).unwrap(), b"my story");
}
