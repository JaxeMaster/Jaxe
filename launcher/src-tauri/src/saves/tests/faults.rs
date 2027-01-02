//! Every change to the disk fails once, in every way it can, and no save is lost.

use super::*;

/// Repeats `work` in new worlds, each time with the next change to the disk failing, in every way it can fail, until
/// all of them did. `check` gets what `work` returned.
fn each_fault(
    name: &str,
    work: impl Fn(&World) -> Done + Sync,
    check: impl Fn(&World, Harm, &Done, &Files) + Sync,
) {
    let try_all = |harm: Harm| {
        for at in 1.. {
            let world = World::new(&format!("{name}-{harm:?}"));
            let before = world.mine();
            harm::plan(at, harm);
            let result = work(&world);
            if !harm::came() {
                assert_eq!(result, Ok(()));
                assert!(at > 5, "{at}");
                break;
            }
            check(&world, harm, &result, &before);
        }
    };
    std::thread::scope(|scope| {
        for harm in [Harm::Once, Harm::Forever, Harm::Half, Harm::Wrong] {
            scope.spawn(move || try_all(harm));
        }
    });
}

/// Whatever fails, the old saves are where they were or whole in a backup the player is told about.
fn check_swap(world: &World, harm: Harm, result: &Done, before: &Files, whole_storage: bool) {
    let now = world.mine();
    let backups = world.backups();
    let kept = |folder: &Path| {
        let there = content(folder);
        let storage = !whole_storage || only(&there, "storage/") == only(before, "storage/");
        only(&there, "saves/") == only(before, "saves/") && storage
    };
    match result {
        Ok(()) => {
            assert!(only(&now, "saves/") == only(&content(&world.other), "saves/"));
            assert!(backups.len() == 1 && kept(&backups[0]), "{backups:?}");
        }
        Err(_) if harm != Harm::Forever => {
            assert_eq!(&now, before);
            // A failed removal of the unused backup leaves one without saves, which no list offers.
            assert!(backups.iter().all(|b| !b.join("saves").exists()));
            assert_eq!(sources::backups(&world.place).len(), 0);
        }
        Err(Stop::Failed(lines)) if &now != before => {
            // The drive went away in the middle. The parts are in the backup or still in their place.
            let backup = &backups[0];
            let told: Vec<_> = lines.iter().map(Text::english).collect();
            assert!(
                told.concat().contains(&*backup.to_string_lossy()),
                "{told:?}"
            );
            let mut together = now;
            together.extend(content(backup));
            for part in ["saves/", "storage/", "settings.ini"] {
                assert_eq!(only(&together, part), only(before, part));
            }
        }
        Err(_) => {}
    }
    if harm != Harm::Forever && result.is_err() {
        // One failure cannot hit both the work and the removal of what it left.
        assert_eq!(world.leftovers(), Vec::<String>::new());
    }
}

#[test]
fn an_import_that_fails_anywhere_keeps_the_saves() {
    each_fault(
        "fault-import",
        |world| {
            let theirs = content(&world.other);
            let result = world.import(false, &Console);
            assert_eq!(content(&world.other), theirs);
            result
        },
        |world, harm, result, before| check_swap(world, harm, result, before, true),
    );
}

#[test]
fn a_preset_without_storage_that_fails_anywhere_keeps_the_saves_and_the_storage() {
    each_fault(
        "fault-preset",
        |world| {
            fs::remove_dir_all(world.other.join("storage")).unwrap();
            world.import(false, &Console)
        },
        |world, harm, result, before| {
            check_swap(world, harm, result, before, result.is_ok());
            if harm != Harm::Forever || result.is_ok() {
                let storage = only(&world.mine(), "storage/");
                assert_eq!(storage, only(before, "storage/"));
            }
        },
    );
}

#[test]
fn a_restore_that_takes_the_storage_away_and_fails_anywhere_keeps_both() {
    each_fault(
        "fault-restore",
        |world| {
            fs::remove_dir_all(world.other.join("storage")).unwrap();
            put(world.other.join(swap::NO_STORAGE), "");
            world.import(true, &Console)
        },
        |world, harm, result, before| {
            check_swap(world, harm, result, before, true);
            assert!(result.is_err() || !world.place.here().join("storage").exists());
        },
    );
}

#[test]
fn saves_that_cannot_be_put_back_can_be_restored_from_the_backup() {
    let mut stuck = 0;
    for at in 1.. {
        let world = World::new("stuck");
        let before = world.mine();
        harm::plan(at, Harm::Twice);
        let result = world.import(false, &Console);
        if !harm::came() {
            result.unwrap();
            break;
        }
        if result.is_ok() || world.mine() == before {
            continue;
        }
        stuck += 1;
        let Err(Stop::Failed(lines)) = result else {
            panic!("{result:?}")
        };
        assert_eq!(lines.last().unwrap().key, "saves.notUndone");
        let backups = sources::backups(&world.place);
        assert_eq!(backups.len(), 1, "{at}");
        import::import(&world.place, &backups[0].path, true, &Console).unwrap();
        for part in ["saves/", "storage/"] {
            assert_eq!(only(&world.mine(), part), only(&before, part), "{at}");
        }
    }
    // The second, third and fourth of the moves.
    assert_eq!(stuck, 3);
}

/// `Harm::Forever` leaves the folders as a launcher does that ends in the middle: nothing is put back or removed.
#[test]
fn a_restore_brings_everything_back_after_a_launcher_ended_in_the_middle_and_another_start() {
    for at in 1.. {
        let world = World::new("ended");
        let start = world.test.dir().join("jaxe/saves");
        fs::create_dir_all(&start).unwrap();
        zip_of(&world.other, &start.join("start.zip"));
        let before = world.mine();
        harm::plan(at, Harm::Forever);
        let result = world.import(false, &Console);
        if !harm::came() {
            result.unwrap();
            assert!(at > 10, "{at}");
            break;
        }
        // The next start, which has a save with a storage of its own for a player without any.
        install_bundled(&world.test).unwrap();
        backup_before_start(&world.test).flatten().unwrap();
        let whole = |now: &Files| {
            ["saves/", "storage/"]
                .iter()
                .all(|part| only(now, part) == only(&before, part))
        };
        let back = whole(&world.mine())
            || sources::backups(&world.place).iter().any(|backup| {
                import::import(&world.place, &backup.path, true, &Console).unwrap();
                whole(&world.mine())
            });
        assert!(back, "{at}");
    }
}

#[test]
fn a_backup_before_a_start_that_fails_anywhere_harms_neither_saves_nor_older_backups() {
    let run = |world: &World| {
        for day in 1..=3 {
            let old = world
                .place
                .auto()
                .join(format!("save-2020010{day}-000000-000"));
            tree::copy(
                &world.place.saves(),
                &old.join("saves"),
                tree::Links::Refuse,
                &Console,
            )
            .unwrap();
        }
    };
    each_fault(
        "fault-backup",
        |world| {
            let (at, harm) = harm::pause();
            run(world);
            harm::plan(at, harm);
            backup::before_start(&world.place).flatten()
        },
        |world, harm, result, before| {
            assert_eq!(&world.mine(), before);
            let whole =
                |folder: &PathBuf| only(&content(folder), "saves/") == only(before, "saves/");
            let mut there: Vec<_> = fs::read_dir(world.place.auto())
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            there.retain(|path| slots::name_of(path).starts_with("save-"));
            // The new one, or all of the old ones.
            let good = there.iter().filter(|folder| whole(folder)).count();
            assert!(good >= 3 && good == there.len(), "{harm:?} {there:?}");
            if harm != Harm::Forever && result.is_err() {
                assert_eq!(world.leftovers(), Vec::<String>::new());
            }
        },
    );
}

#[test]
fn a_copied_profile_is_whole_or_not_there() {
    each_fault(
        "fault-profile",
        |world| {
            profiles::create(&world.test.install, "Second", Some(&world.place), &Console)
                .map(|_| ())
        },
        |world, harm, result, before| {
            assert_eq!(&world.mine(), before);
            let known = profiles::all(&world.test.install).unwrap();
            assert_eq!(known.len(), 1 + usize::from(result.is_ok()));
            if let Some(new) = known.get(1) {
                let saves = only(before, "saves/");
                assert_eq!(content(&new.data.join(TITLE)), saves);
            }
            if harm != Harm::Forever && result.is_err() {
                assert_eq!(world.leftovers(), Vec::<String>::new());
            }
        },
    );
}

#[test]
fn an_export_that_fails_anywhere_leaves_no_file() {
    each_fault(
        "fault-export",
        |world| portable::export(&world.place, &world.test.dir().join("out.zip"), &Console),
        |world, _, result, before| {
            assert_eq!(&world.mine(), before);
            assert_eq!(world.test.dir().join("out.zip").exists(), result.is_ok());
            assert_eq!(world.leftovers(), Vec::<String>::new());
        },
    );
}

/// What was in the shared folder before the older install's data came: nothing, settings, or also an empty folder for
/// saves.
#[test]
fn data_of_an_older_install_that_cannot_be_brought_over_leaves_the_shared_folder_as_it_was() {
    for before in ["nothing", "settings", "empty"] {
        each_fault(
            &format!("fault-migrate-{before}"),
            |world| {
                let (at, harm) = harm::pause();
                let here = world.place.here();
                let legacy = world.test.dir().join("jaxe/data").join(TITLE);
                fs::create_dir_all(legacy.parent().unwrap()).unwrap();
                fs::rename(&here, &legacy).unwrap();
                if before != "nothing" {
                    put(here.join("settings.ini"), "shared");
                }
                if before == "empty" {
                    put(here.join("pad.ini"), "pad");
                    fs::create_dir_all(account_in(&here.join("saves"))).unwrap();
                }
                harm::plan(at, harm);
                migrate::bring(&legacy, &here)
            },
            |world, harm, result, all| {
                let legacy = world.test.dir().join("jaxe/data").join(TITLE);
                assert_eq!(&content(&legacy), all);
                let here = world.place.here();
                let done = slots::has_saves(&here.join("saves")).unwrap();
                if done {
                    // The storage goes first, so saves without theirs cannot be there.
                    let now = content(&here);
                    assert_eq!(only(&now, "saves/"), only(all, "saves/"));
                    assert_eq!(only(&now, "storage/"), only(all, "storage/"));
                }
                assert!(done || result.is_err());
                if before != "nothing" && harm != Harm::Forever {
                    assert_eq!(fs::read(here.join("settings.ini")).unwrap(), b"shared");
                }
                if harm != Harm::Forever && result.is_err() {
                    assert_eq!(world.leftovers(), Vec::<String>::new());
                    // The next start tries again and gets everything.
                    migrate::bring(&legacy, &here).unwrap();
                    assert!(slots::has_saves(&here.join("saves")).unwrap());
                }
            },
        );
    }
}

/// Tune tries a copy again that was not made. One that was made must not count as that, whatever went wrong after it:
/// each further one pushes out another from before.
#[test]
fn a_backup_says_whether_it_was_made_when_an_older_one_cannot_go() {
    let mut late = 0;
    for at in 1.. {
        let world = World::new("backup-fault");
        for _ in 0..3 {
            backup_before_start(&world.test).flatten().unwrap();
        }
        let newest = || sources::backups(&world.place)[0].path.clone();
        let before = newest();
        harm::plan(at, Harm::Forever);
        let result = backup_before_start(&world.test);
        if !harm::came() {
            break;
        }
        assert_eq!(result.is_ok(), newest() != before, "{at}: {result:?}");
        late += usize::from(matches!(result, Ok(Err(_))));
    }
    // The oldest one could not be moved away.
    assert!(late > 0);
}
