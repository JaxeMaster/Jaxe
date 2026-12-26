//! The folders and steps that `jaxe.ps1` and this launcher get.

use std::fs;
use std::path::{Path, PathBuf};

use super::super::tests::{TITLE, account_in, manifest, put, same_names, slot, zip_of};
use crate::testing::link;

pub const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const SECOND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

pub struct Case {
    pub name: &'static str,
    pub make: fn(&Path),
    /// `@` is the case's folder.
    pub steps: &'static [&'static str],
    /// Only the first word of what is said counts, where .NET says why or this launcher has a better text.
    pub loose: bool,
}

const fn case(name: &'static str, make: fn(&Path), steps: &'static [&'static str]) -> Case {
    Case {
        name,
        make,
        steps,
        loose: false,
    }
}

const fn loose(name: &'static str, make: fn(&Path), steps: &'static [&'static str]) -> Case {
    Case {
        loose: true,
        ..case(name, make, steps)
    }
}

pub fn data(dir: &Path) -> PathBuf {
    dir.join("local/jaxe/data").join(TITLE)
}

fn home(dir: &Path) -> PathBuf {
    dir.join("local/jaxe/save-identities")
}

/// The player's own saves.
fn mine(dir: &Path) {
    let account = account_in(&data(dir).join("saves"));
    slot(&account, "SARC0001", 3, "my story");
    slot(&account, "Player", 1, "my settings");
    put(data(dir).join("storage/state"), "mine");
    put(data(dir).join("settings.ini"), "choices");
}

/// Another launcher's data folder, with the saves of somebody else beside the player's.
fn theirs(folder: &Path) {
    slot(
        &account_in(&folder.join("saves")),
        "SARC0002",
        2,
        "their story",
    );
    put(folder.join("saves/other-account/x"), "somebody");
    put(folder.join("storage/state"), "theirs");
}

/// The player's saves after a crash during the first save to another slot, and a backup that was made of such saves.
pub fn unfinished(dir: &Path) {
    mine(dir);
    let staged = "SARC0004~f3a9/v1.new/0";
    put(account_in(&data(dir).join("saves")).join(staged), "half");
    let old = dir.join("local/jaxe/backups/7952987A/auto/save-20200101-000000-000/saves");
    slot(&account_in(&old), "SARC0001", 2, "older");
    put(account_in(&old).join(staged), "half");
}

fn both(dir: &Path) {
    mine(dir);
    theirs(&dir.join("other/data").join(TITLE));
}

fn profile(dir: &Path, id: &str, name: &str) {
    put(home(dir).join(id).join("name.txt"), name);
    let account = account_in(&home(dir).join(id).join("data").join(TITLE).join("saves"));
    slot(&account, "SARC0005", 1, id);
}

/// A version whose files are incomplete.
fn broken(account: &Path, name: &str, version: u32) {
    slot(account, name, version, "x");
    let folder = account.join(format!("{name}~f3a9/v{version}"));
    fs::remove_file(folder.join("1")).unwrap();
}

fn benchmark(dir: &Path, version: u32) -> PathBuf {
    let account = account_in(&dir.join("jaxe/bench/save"));
    slot(&account, "SARC0015", version, "bench");
    slot(&account, "Player", 1, "bench settings");
    account
}

pub fn cases() -> Vec<Case> {
    vec![
        case(
            "import-data",
            both,
            &[
                "import @/other/data",
                "backups",
                "restore-newest",
                "backups",
            ],
        ),
        case("import-install", both, &["import @/other"]),
        case(
            "import-saves",
            both,
            &["import @/other/data/7952987A/saves"],
        ),
        case(
            "import-into-nothing",
            |d| theirs(&d.join("other")),
            &["import @/other", "backups"],
        ),
        case(
            "import-account",
            both,
            &[
                "import @/other/data/7952987A/saves/0009000000000001/00000000-0000-0000-0000-00007952987a",
            ],
        ),
        case(
            "import-without-storage",
            |d| {
                both(d);
                fs::remove_dir_all(d.join("other/data/7952987A/storage")).unwrap();
            },
            &["import @/other/data", "restore-newest"],
        ),
        case(
            "import-over-no-storage",
            |d| {
                both(d);
                fs::remove_dir_all(data(d).join("storage")).unwrap();
            },
            &["import @/other/data", "restore-newest", "backups"],
        ),
        case(
            "import-program",
            |d| {
                both(d);
                put(d.join("other/jaxe.exe"), "");
                put(d.join("other/bin/jaxe.exe"), "");
            },
            &["import @/other/jaxe.exe", "import @/other/bin/jaxe.exe"],
        ),
        case(
            "import-program-alone",
            |d| {
                mine(d);
                put(d.join("alone/bin/jaxe.exe"), "");
            },
            &["import @/alone/bin/jaxe.exe"],
        ),
        case(
            "import-zip",
            |d| {
                both(d);
                zip_of(&d.join("other"), &d.join("other.zip"));
            },
            &["import @/other.zip"],
        ),
        case(
            "import-preset",
            |d| {
                mine(d);
                let loose = d.join("preset/some/wrapper");
                slot(&loose, "SARC0100", 7, "all done");
                slot(&loose, "Player", 7, "player");
                put(d.join("preset/some/readme.txt"), "hello");
                zip_of(&d.join("preset"), &d.join("preset.zip"));
                fs::remove_dir_all(d.join("preset")).unwrap();
            },
            &["import @/preset.zip", "backups"],
        ),
        case(
            "import-preset-with-storage",
            |d| {
                mine(d);
                slot(&d.join("preset/a/slots"), "SARC0100", 7, "all done");
                put(d.join("preset/b/Storage/state"), "preset");
                zip_of(&d.join("preset"), &d.join("preset.zip"));
            },
            &["import @/preset.zip", "import @/preset"],
        ),
        case(
            "import-recovered",
            |d| {
                both(d);
                let account = account_in(&d.join("other/data/7952987A/saves"));
                broken(&account, "SARC0002", 3);
                slot(&account, "SARC0003", 6, "older");
                put(account.join("SARC0003~f3a9/v7/manifest"), "half");
                slot(&account, "SARC0003", 5, "oldest");
                put(account.join("SARC0003~f3a9/v10.new/0"), "unfinished");
                put(account.join("SARC0003~f3a9/v08/0"), "odd");
            },
            &["import @/other/data", "import @/other"],
        ),
        case(
            "import-refused",
            |d| {
                both(d);
                fs::create_dir_all(d.join("empty")).unwrap();
                for one in ["a", "b"] {
                    slot(&d.join("many").join(one), "SARC0001", 1, one);
                }
                slot(&account_in(&d.join("player/saves")), "Player", 1, "x");
                broken(&account_in(&d.join("half/saves")), "SARC0001", 1);
                slot(&account_in(&d.join("blank/saves")), "SARC0001", 1, "");
                let odd = account_in(&d.join("wrong/saves")).join("SARC0001~f3a9/v1");
                put(odd.join("0"), "x");
                put(odd.join("manifest"), manifest("SARC0002", &["x"]));
                let odd = account_in(&d.join("bare/saves")).join("SARC0001~f3a9/v1");
                put(odd.join("manifest"), manifest("SARC0001", &[]));
                theirs(&d.join("local/BlyatWare/data").join(TITLE));
                slot(&d.join("loose/blyatware"), "SARC0001", 1, "x");
            },
            &[
                "import @/empty",
                "import @/many",
                "import @/player",
                "restore @/player",
                "import @/half",
                "import @/blank",
                "import @/wrong",
                "import @/bare",
                "import @/local/BlyatWare",
                "import @/loose",
                "import @/local/jaxe/data",
                "import @/local/jaxe/data/7952987A/saves",
                "import @/local/jaxe/data/7952987A/saves/0009000000000001",
                "import @/local",
                "runs yes",
                "import @/other/data",
                "runs no",
            ],
        ),
        loose(
            "import-missing",
            mine,
            &["import @/nowhere", "import @/nowhere.zip"],
        ),
        case(
            "restore-older",
            |d| {
                mine(d);
                // As older launchers kept them: the accounts in the folder, or no word about the storage.
                slot(
                    &data(d).join("auto-backups/save-20200101-000000"),
                    "x",
                    1,
                    "x",
                );
                let account = account_in(&data(d).join("auto-backups/save-20200102-000000"));
                slot(&account, "SARC0001", 1, "older");
                let old = d.join("local/jaxe/backups/7952987A/save-20200103-000000-000");
                slot(&account_in(&old.join("saves")), "SARC0001", 2, "old");
                slot(&account_in(&old.join("saves")), "Player", 2, "old");
                put(d.join("local/jaxe/backups/7952987A/notes/saves/x"), "");
            },
            &[
                "backups",
                "restore @/local/jaxe/data/7952987A/auto-backups/save-20200102-000000",
                "restore @/local/jaxe/backups/7952987A/save-20200103-000000-000/saves",
            ],
        ),
        case(
            "backup",
            |d| {
                mine(d);
                for old in [
                    "save-20200101-000000-000",
                    "save-20200102-000000-000",
                    "save-mine",
                    "other",
                ] {
                    put(
                        d.join("local/jaxe/backups/7952987A/auto")
                            .join(old)
                            .join("saves/x"),
                        old,
                    );
                }
            },
            &["backup", "backup", "backup", "backup", "backups"],
        ),
        case(
            "backup-nothing",
            |d| {
                put(data(d).join("settings.ini"), "choices");
            },
            &["backup", "backups"],
        ),
        case(
            "backup-other-account",
            |d| {
                put(data(d).join("saves/other/x"), "x");
            },
            &["backup", "backups"],
        ),
        case(
            "backup-broken",
            |d| {
                mine(d);
                fs::remove_dir_all(data(d).join("storage")).unwrap();
            },
            &["backup", "backups"],
        ),
        case(
            "backup-incomplete",
            |d| {
                mine(d);
                broken(&account_in(&data(d).join("saves")), "SARC0009", 1);
            },
            &["backup", "backups"],
        ),
        case(
            "bundled",
            |d| {
                put(data(d).join("settings.ini"), "choices");
                slot(&d.join("preset"), "SARC0000", 1, "start");
                fs::create_dir_all(d.join("jaxe/saves")).unwrap();
                zip_of(&d.join("preset"), &d.join("jaxe/saves/start.zip"));
            },
            &["bundled", "bundled"],
        ),
        case(
            "bundled-not-needed",
            |d| {
                mine(d);
                put(d.join("jaxe/saves/start.zip"), "no zip");
            },
            &["bundled"],
        ),
        case(
            "bundled-broken",
            |d| {
                put(d.join("jaxe/saves/start.zip"), "no zip");
            },
            &["bundled"],
        ),
        case(
            "migrate-whole",
            |d| {
                theirs(&d.join("jaxe/data").join(TITLE));
                put(d.join("jaxe/data/7952987A/temp/x"), "x");
                put(d.join("jaxe/data/7952987A/pad.ini"), "pad");
            },
            &["migrate", "migrate"],
        ),
        case(
            "migrate-settings-only",
            |d| {
                put(d.join("jaxe/data/7952987A/settings.ini"), "old");
            },
            &["migrate"],
        ),
        case(
            "migrate-beside-settings",
            |d| {
                theirs(&d.join("jaxe/data").join(TITLE));
                put(d.join("jaxe/data/7952987A/settings.ini"), "old");
                put(data(d).join("settings.ini"), "new");
            },
            &["migrate"],
        ),
        case(
            "migrate-over-empty",
            |d| {
                let old = d.join("jaxe/data").join(TITLE);
                theirs(&old);
                for name in ["settings.ini", "launcher-wrote.ini", "pad.ini", "hud.ini"] {
                    put(old.join(name), "old");
                }
                fs::create_dir_all(account_in(&data(d).join("saves"))).unwrap();
                put(data(d).join("storage/state"), "stale");
                put(data(d).join("settings.ini"), "new");
                put(data(d).join("pad.ini"), "new");
            },
            &["migrate", "migrate"],
        ),
        case(
            "migrate-over-empty-without-settings",
            |d| {
                let old = d.join("jaxe/data").join(TITLE);
                theirs(&old);
                for name in ["settings.ini", "launcher-wrote.ini", "pad.ini"] {
                    put(old.join(name), "old");
                }
                fs::create_dir_all(data(d).join("saves")).unwrap();
                put(data(d).join("launcher-wrote.ini"), "new");
                put(data(d).join("hud.ini"), "new");
            },
            &["migrate"],
        ),
        case(
            "migrate-keeps-progress",
            |d| {
                mine(d);
                theirs(&d.join("jaxe/data").join(TITLE));
            },
            &["migrate"],
        ),
        case(
            "migrate-not-for-profiles",
            |d| {
                profile(d, FIRST, "First");
                theirs(&d.join("jaxe/data").join(TITLE));
            },
            &["select aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "migrate"],
        ),
        case(
            "profiles",
            |d| {
                mine(d);
                profile(d, SECOND, "\u{feff} Zoë 2 \r\n");
                profile(d, FIRST, "First");
                // Not one of them is a profile.
                profile(d, "cccccccccccccccccccccccccccccccc", "a/b");
                profile(d, "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCD", "Upper");
                profile(d, "short", "Short");
                put(
                    home(d).join("dddddddddddddddddddddddddddddddd/name.txt"),
                    "No data",
                );
                put(
                    home(d).join("eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee/data/x"),
                    "no name",
                );
            },
            &[
                "names",
                "list",
                "select bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "list",
                "profile",
                "backup",
                "backups",
                "select cccccccccccccccccccccccccccccccc",
                "select AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "select Default",
                "select nothing",
                "list",
                "rename aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa zoë 2",
                "rename aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa DEFAULT",
                "rename aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa first",
                "rename default Mine",
                "rename cccccccccccccccccccccccccccccccc Mine",
                "names",
                "select default",
                "names",
            ],
        ),
        case(
            "new-profile",
            mine,
            &[
                "new   My   save ",
                "names",
                "list",
                "copy Again",
                "new my   SAVE",
                "new a/b",
                "new 1234567890123456789012345",
                "new 123456789012345678901234",
                "new Привет_1.-",
                "runs yes",
                "new Other",
                "select default",
                "runs no",
                "select default",
            ],
        ),
        case("copy-profile", mine, &["copy Second", "names"]),
        case(
            "copy-nothing",
            |d| put(data(d).join("settings.ini"), "x"),
            &["copy Second", "names"],
        ),
        case(
            "unknown-profile",
            |d| {
                mine(d);
                put(home(d).join("active.txt"), "0123");
            },
            &["profile"],
        ),
        case(
            "spaces-around-the-active-profile",
            |d| {
                profile(d, FIRST, "First");
                put(home(d).join("active.txt"), format!("\u{feff}{FIRST}\r\n"));
            },
            &["profile", "list", "account"],
        ),
        case(
            "export",
            both,
            &[
                "export @/out.zip",
                "import @/other/data",
                "restore @/out.zip",
            ],
        ),
        case(
            "export-without-storage",
            |d| {
                mine(d);
                fs::remove_dir_all(data(d).join("storage")).unwrap();
            },
            &["export @/out.zip", "restore @/out.zip"],
        ),
        case(
            "export-refused",
            |d| {
                mine(d);
                broken(&account_in(&data(d).join("saves")), "SARC0009", 1);
            },
            &[
                "export @/local/jaxe/data/7952987A/x.zip",
                "export @/out.zip",
                "runs yes",
                "export @/out.zip",
            ],
        ),
        case(
            "benchmark",
            |d| {
                mine(d);
                benchmark(d, 4);
            },
            &["benchmark @/bench"],
        ),
        loose(
            "benchmark-incomplete",
            |d| {
                mine(d);
                broken(&benchmark(d, 4), "SARC0015", 5);
            },
            &["benchmark @/bench"],
        ),
        loose(
            "benchmark-other-slot",
            |d| {
                slot(&benchmark(d, 4), "SARC0016", 1, "x");
            },
            &["benchmark @/bench"],
        ),
        case(
            "sources",
            |d| {
                mine(d);
                let save = |folder: &str, name: &str, version| {
                    let saves = d.join(folder).join("saves");
                    slot(&account_in(&saves), name, version, folder);
                };
                save("local/VIctory/data/7952987A", "SARC0002", 1);
                save("local/VIctory/data/7952987A", "SARC0001", 9);
                save("roaming/app.skuza.vodka/data/7952987A", "SARC0003", 2);
                save("local/revictory/7952987A", "SARC0004", 3);
                save("local/larp", "SARC0005", 4);
                save("local/BLYATWARE/data/7952987A", "SARC0006", 5);
                save("roaming/Vendor/NewFork/data/7952987A", "SARC0007", 6);
                save("roaming/Vendor/Saved/7952987A", "SARC0007", 6);
                save("roaming/Vendor/cache", "SARC0007", 7);
                save("roaming/Vendor/data", "SARC0007", 7);
                save("local/Temp", "SARC0007", 8);
                save("LocalLow/Standalone", "SARC0008", 7);
                save("portable/data/7952987A", "Player", 8);
                save("portable2/data/7952987A", "SARC0009", 9);
                save("portable2/sub/data/7952987A", "SARC0009", 9);
                save("jaxe/data/7952987A", "SARC0010", 10);
                broken(&account_in(&d.join("half/saves")), "SARC0001", 1);
            },
            &["sources"],
        ),
        case(
            "reset-game",
            mine,
            &["reset-game", "reset-game", "runs yes", "reset-game"],
        ),
        case(
            "reset-game-again",
            |d| {
                mine(d);
                put(data(d).join("settings.ini.old"), "older");
            },
            &["reset-game"],
        ),
        loose(
            "import-zip-with-a-name-twice",
            |d| {
                both(d);
                let from = d.join("other/data").join(TITLE);
                put(from.join("storage/other"), "other");
                zip_of(&from, &d.join("twice.zip"));
                same_names(&d.join("twice.zip"), "storage/state", "storage/other");
            },
            &["import @/twice.zip"],
        ),
        loose(
            "dead-link",
            |d| {
                mine(d);
                let old = "local/jaxe/backups/7952987A/auto/save-20200101-000000-000/saves/x";
                put(d.join(old), "old");
                let account = account_in(&data(d).join("saves"));
                link(&d.join("unplugged"), &account.join("SARC0002~f3a9"));
            },
            &["backup", "backup", "export @/out.zip"],
        ),
        loose(
            "dead-storage",
            |d| {
                mine(d);
                fs::remove_dir_all(data(d).join("storage")).unwrap();
                link(&d.join("unplugged"), &data(d).join("storage"));
            },
            &["backup", "backup"],
        ),
        case(
            "export-linked-saves",
            |d| {
                mine(d);
                fs::rename(data(d).join("saves"), d.join("moved")).unwrap();
                link(&d.join("moved"), &data(d).join("saves"));
            },
            &["export @/out.zip"],
        ),
        loose(
            "export-linked-storage",
            |d| {
                mine(d);
                fs::rename(data(d).join("storage"), d.join("moved")).unwrap();
                link(&d.join("moved"), &data(d).join("storage"));
            },
            &["export @/out.zip"],
        ),
        loose("held", both, &["import @/other/data", "export @/out.zip"]),
    ]
}
