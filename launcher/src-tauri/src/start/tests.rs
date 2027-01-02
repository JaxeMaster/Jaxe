//! Starts with a stand-in for the engine, and what is left when something on the way fails. The comparison with
//! `jaxe.ps1` is in `parity`.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::addons::Prepared;
use crate::files;
use crate::hardware::engine::{LENS, knows};
use crate::launch::policy::LIGHTING;
use crate::launch::{Menus, Plan, Run};
use crate::settings::Settings;
use crate::testing::{self, Test};
use crate::title::Title;
use crate::ui::{Script, Stop};

use super::command::Launch;
use super::engine::fetch;
use super::recovery;
use super::run::{Basis, How, finish_update, free_stamp};

const FILE: &str = "[a]\r\nfov_scale = 1.1\r\nunknown = 1\r\n";
pub(super) const SETTINGS: &str = "local/jaxe/data/AB12/settings.ini";

/// An install with a game and its settings.
pub(super) fn place(name: &str) -> Test {
    let test = testing::ctx(name);
    test.file("jaxe/bin/jaxe.exe", "engine lens_flare_intensity");
    test.file("game/Game.exe", "game");
    test.file(
        "game/MicrosoftGame.Config",
        r#"<Game><Executable Name="Game.exe"/><TitleId>AB12</TitleId></Game>"#,
    );
    test.file(SETTINGS, FILE);
    let game = test.dir().join("game");
    test.change(&[("GameDir", game.to_str().unwrap())]).unwrap();
    test
}

pub(super) fn basis(test: &Test, settings: Settings) -> Basis {
    let engine = test.install.engine();
    Basis {
        dir: test.dir().join("game"),
        title: Title {
            exe: "Game.exe".to_owned(),
            id: "AB12".to_owned(),
        },
        settings,
        hardware: Default::default(),
        addons: Prepared {
            menus: Menus {
                vise: false,
                kerosene: false,
            },
            vise_wanted: false,
            deployed_mods: vec![],
        },
        engine_hash: files::sha256(&engine).unwrap(),
        engine,
        recovery: None,
        unsaved: vec![],
    }
}

pub(super) fn plan() -> Plan {
    Plan {
        env: [("JAXE_LOG", "info"), ("JAXE_EMPTY", "")]
            .into_iter()
            .collect(),
        cmd: vec!["--gpu".to_owned(), "--console".to_owned(), "ps5".to_owned()],
        game: [("frame_gen", "off"), ("fov_scale", "1.3")]
            .into_iter()
            .collect(),
        ..Plan::default()
    }
}

fn launch(test: &Test, ui: &Script, how: &How) -> Result<Option<Launch>, Stop> {
    basis(test, test.settings()).launch(&test.ctx, ui, how, plan())
}

fn in_folder(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A stand-in that writes down how it was started, and ends with this code.
fn recorder(test: &Test, code: i32) {
    let engine = test.install.engine();
    #[cfg(unix)]
    testing::program(
        &engine,
        &format!(
            "pwd -P > \"$JAXE_GAME_DIR/folder.txt\"\ncd \"$JAXE_GAME_DIR\"\nenv > env.txt\n\
             printf '%s\\n' \"$@\" > args.txt\necho out\necho err >&2\nexit {code}"
        ),
    );
    #[cfg(windows)]
    crate::process::stand_in::put(
        &engine,
        &format!("record\nout out\\n\nerr err\\n\nexit {code}"),
    );
}

#[test]
fn the_engine_gets_its_own_switches_and_none_that_are_left_over() {
    if std::env::var_os("JAXE_STALE").is_none() {
        // Once more, as a launcher that has switches of another start.
        let name = "start::tests::the_engine_gets_its_own_switches_and_none_that_are_left_over";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .envs([
                ("JAXE_STALE", "1"),
                ("JAXE_LOG", "trace"),
                ("jaxe_lower", "1"),
            ])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}"
        );
        return;
    }
    let test = place("start-recorder");
    recorder(&test, 3);
    test.change(&[("Intro", "Skip")]).unwrap();
    let launch = launch(&test, &Script::default(), &How::new(Run::Play))
        .unwrap()
        .unwrap();
    let expected = launch.env.clone();
    let mut started = launch.go(&test.ctx, &Script::default()).unwrap();
    assert_eq!(started.child.wait().unwrap().code(), Some(3));

    let game = test.dir().join("game");
    let seen = fs::read_to_string(game.join("env.txt")).unwrap();
    let mut seen: Vec<_> = seen
        .lines()
        .filter(|line| {
            line.get(..5)
                .is_some_and(|start| start.eq_ignore_ascii_case("jaxe_"))
        })
        .map(str::to_owned)
        .collect();
    let mut expected: Vec<_> = expected.iter().map(|(k, v)| format!("{k}={v}")).collect();
    seen.sort();
    expected.sort();
    assert_eq!(seen, expected);
    assert!(seen.contains(&"JAXE_LOG=info".to_owned()));

    let args = fs::read_to_string(game.join("args.txt")).unwrap();
    let program = game.join("Game.exe").display().to_string();
    let words = [
        "run",
        &program,
        "--execute",
        "--gpu",
        "--console",
        "ps5",
        "--",
        "-skipToIIS",
    ];
    assert_eq!(args.lines().collect::<Vec<_>>(), words);
    let folder = fs::read_to_string(game.join("folder.txt")).unwrap();
    let real = |path: &Path| fs::canonicalize(path).unwrap();
    assert_eq!(real(Path::new(folder.trim_end())), real(&test.install.root));
    assert_eq!(fs::read_to_string(&started.log).unwrap(), "err\n");
    assert_eq!(
        fs::read_to_string(started.log.with_extension("")).unwrap(),
        "out\n"
    );
    let history =
        fs::read_to_string(test.install.logs().join("launcher/play-history.csv")).unwrap();
    assert!(history.contains("\"started\""), "{history}");
}

#[test]
fn a_folder_with_spaces_and_quotes_stays_one_argument() {
    let test = place("start-words");
    recorder(&test, 0);
    let dir = test.dir().join("Jörg's 'Game' $HOME & 100% (1)");
    fs::create_dir_all(&dir).unwrap();
    for name in ["Game.exe", "MicrosoftGame.Config"] {
        fs::copy(test.dir().join("game").join(name), dir.join(name)).unwrap();
    }
    test.change(&[("GameDir", dir.to_str().unwrap())]).unwrap();
    let mut basis = basis(&test, test.settings());
    basis.dir = dir.clone();
    let how = How::new(Run::Play);
    let launch = basis
        .launch(&test.ctx, &Script::default(), &how, plan())
        .unwrap()
        .unwrap();
    assert_eq!(
        launch.arguments[1],
        format!("\"{}\"", dir.join("Game.exe").display())
    );
    launch
        .go(&test.ctx, &Script::default())
        .unwrap()
        .child
        .wait()
        .unwrap();
    let args = fs::read_to_string(dir.join("args.txt")).unwrap();
    assert_eq!(args.lines().nth(1), dir.join("Game.exe").to_str());
}

#[test]
fn an_engine_that_cannot_start_is_told_and_noted() {
    let test = place("start-broken");
    let ui = Script::default();
    let launch = launch(&test, &ui, &How::new(Run::Play)).unwrap().unwrap();
    // Gone between the checks and the start.
    fs::remove_file(test.install.engine()).unwrap();
    assert!(matches!(launch.go(&test.ctx, &ui), Err(Stop::Failed(_))));
    let logs = test.install.logs();
    let history = fs::read_to_string(logs.join("launcher/play-history.csv")).unwrap();
    assert!(history.contains("\"failed\""), "{history}");
    assert!(!logs.join("launcher/last-play.json").exists());
}

/// A save of the player's, as far as a backup looks at it.
fn save(test: &Test) {
    let account = crate::saves::account(test).replace('\\', "/");
    let version = format!("local/jaxe/data/AB12/saves/{account}/SARC0001~f3a9/v1");
    let texts = ["SARC0001", "SARC0001", "Save Game Data"];
    let text = |t: &str| [&(t.len() as u32).to_le_bytes(), t.as_bytes()].concat();
    let manifest: Vec<u8> = texts.into_iter().flat_map(text).collect();
    test.file(&format!("{version}/manifest"), manifest);
    test.file(&format!("{version}/0"), "my story");
}

/// The copies of the saves that starts made, oldest first.
fn backups(test: &Test) -> Vec<String> {
    in_folder(&test.dir().join("local/jaxe/backups/AB12/auto"))
}

#[test]
fn a_tune_takes_one_place_among_the_backups_of_the_saves_and_every_play_one() {
    let test = place("start-backups");
    save(&test);
    let ui = Script::default();
    let start = |how: How| {
        assert!(launch(&test, &ui, &how).unwrap().is_some());
        backups(&test)
    };
    let mut before = vec![];
    for _ in 0..3 {
        before = start(How::new(Run::Play));
    }
    assert_eq!(before.len(), 3);

    // Four steps. Three are kept in all, so a copy at each would leave none from before.
    let input = test.dir().join("input.txt");
    let mut after = vec![];
    for step in 0..4 {
        after = start(How::tune(input.clone(), step == 0));
    }
    assert_eq!(after.len(), 3);
    assert_eq!(after[..2], before[1..]);
    assert!(!before.contains(&after[2]));

    let later = start(How::new(Run::Play));
    assert_eq!(later[..2], after[1..]);
    assert_eq!(ui.told(), [""; 0]);
}

#[test]
fn a_backup_that_failed_is_still_to_be_made() {
    let test = place("start-backup-failed");
    save(&test);
    let ui = Script::default();
    let how = How::tune(test.dir().join("input.txt"), true);
    // Something is in the way of the first copy: the game starts all the same.
    let taken = test.dir().join("local/jaxe/backups");
    fs::write(&taken, "").unwrap();
    assert!(launch(&test, &ui, &how).unwrap().is_some());
    assert!(how.backup.get());

    fs::remove_file(&taken).unwrap();
    assert!(launch(&test, &ui, &how).unwrap().is_some());
    assert!(!how.backup.get());
    assert_eq!(backups(&test).len(), 1);
    assert!(launch(&test, &ui, &how).unwrap().is_some());
    assert_eq!(backups(&test).len(), 1);
}

#[test]
fn a_declined_preview_leaves_everything_as_it_was() {
    for replay in [false, true] {
        let test = place(&format!("start-declined-{replay}"));
        let how = How {
            review: true,
            replay,
            ..How::new(Run::Play)
        };
        let ui = Script::answering(&[None]);
        assert!(launch(&test, &ui, &how).unwrap().is_none());
        assert_eq!(ui.told().len(), 1);
        assert_eq!(fs::read_to_string(test.dir().join(SETTINGS)).unwrap(), FILE);
        assert_eq!(
            in_folder(&test.dir().join("local/jaxe/data/AB12")),
            ["settings.ini"]
        );
        assert_eq!(in_folder(&test.install.logs()), [""; 0]);
    }
}

#[test]
fn a_resumed_launch_does_not_touch_the_games_own_settings() {
    let test = place("start-resumed");
    let how = How {
        replay: true,
        ..How::new(Run::Play)
    };
    let launch = launch(&test, &Script::answering(&[Some(0)]), &how)
        .unwrap()
        .unwrap();
    assert_eq!(launch.env.text("JAXE_RECOVERY_SESSION"), "1");
    assert!(!launch.repeatable);
    let data = test.dir().join("local/jaxe/data/AB12");
    assert_eq!(fs::read_to_string(data.join("settings.ini")).unwrap(), FILE);
    let once = fs::read_to_string(data.join("settings-recovery.ini")).unwrap();
    assert_eq!(once, "[untested]\r\nframe_gen = off\r\nfov_scale = 1.3\r\n");
}

#[test]
#[cfg(unix)]
fn a_folder_that_cannot_be_written_stops_the_start_and_keeps_the_settings_whole() {
    use std::os::unix::fs::PermissionsExt;
    let test = place("start-readonly");
    let data = test.dir().join("local/jaxe/data/AB12");
    let allow = |mode| fs::set_permissions(&data, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    let result = launch(&test, &Script::default(), &How::new(Run::Play));
    allow(0o755);
    assert!(matches!(result, Err(Stop::Failed(_))));
    assert_eq!(fs::read_to_string(data.join("settings.ini")).unwrap(), FILE);
    assert_eq!(in_folder(&data), ["settings.ini"]);
}

#[test]
fn the_lighting_fix_needs_all_of_its_shaders() {
    let test = place("start-lighting");
    let start = || {
        let mut plan = plan();
        plan.env.set("JAXE_RADEON_LIGHTING", "1");
        let ui = Script::default();
        let how = How::new(Run::Play);
        let launch = basis(&test, test.settings()).launch(&test.ctx, &ui, &how, plan);
        (launch.unwrap().is_some(), ui.told().len())
    };
    let file = |name: &str| format!("jaxe/bin/shader-replace/{name}.compute.dxil");
    LIGHTING
        .iter()
        .for_each(|name| drop(test.file(&file(name), "")));
    assert_eq!(start(), (true, 0));
    fs::remove_file(test.dir().join(file(LIGHTING[10]))).unwrap();
    assert_eq!(start(), (false, 1));
}

#[test]
fn a_switch_of_several_lines_is_not_written_to_the_log() {
    let test = place("start-lines");
    let mut plan = plan();
    plan.env.set("JAXE_LINES", "a\r\nsecond");
    let (ui, how) = (Script::default(), How::new(Run::Play));
    let basis = basis(&test, test.settings());
    let launch = basis.launch(&test.ctx, &ui, &how, plan).unwrap().unwrap();
    assert_eq!(launch.env.text("JAXE_LINES"), "a\r\nsecond");
    let notes = test
        .install
        .logs()
        .join(format!("settings-{}.txt", launch.stamp));
    let notes = fs::read_to_string(notes).unwrap();
    assert!(notes.contains("\r\nJAXE_LINES=<redacted>\r\n") && !notes.contains("second"));
}

#[test]
fn two_starts_in_a_second_have_files_of_their_own() {
    let test = place("start-stamps");
    let logs = test.install.logs();
    fs::create_dir_all(&logs).unwrap();
    let mut stamps = vec![];
    for n in 0..4 {
        let stamp = free_stamp(&logs);
        let name = match n % 2 {
            0 => format!("settings-{stamp}.txt"),
            _ => format!("run-{stamp}.log.err"),
        };
        fs::write(logs.join(name), "").unwrap();
        assert!(!stamps.contains(&stamp));
        stamps.push(stamp);
    }
}

#[test]
fn an_engine_put_beside_the_running_one_takes_its_place() {
    let test = place("start-newer");
    let engine = test.install.engine();
    finish_update(&engine).unwrap();
    test.file("jaxe/bin/jaxe.exe.new", "newer JAXE_STARBURST");
    assert!(!knows(&engine, LENS));
    finish_update(&engine).unwrap();
    assert!(knows(&engine, LENS));
    assert_eq!(in_folder(&test.install.bin()), ["jaxe.exe"]);
}

/// A package, and a server that has it.
fn package(test: &Test, files: &[(&str, &str)]) -> (String, String) {
    let path = test.dir().join("package.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, content) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let bytes = fs::read(path).unwrap();
    let sha = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 2048]);
            let length = bytes.len();
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&bytes));
        }
    });
    (url, sha)
}

const PACKAGE: [(&str, &str); 3] = [
    ("jaxe-rx6000.exe", "new"),
    ("shader-replace-rx6000/a.dxil", "new"),
    ("shader-replace-rx6000/deep/b.dxil", "new"),
];

/// An install with version 2 of the package.
fn with_older(name: &str) -> Test {
    let test = place(name);
    test.file("jaxe/bin/jaxe-rx6000.exe", "old");
    test.file("jaxe/bin/jaxe-rx6000.ver", "2");
    test.file("jaxe/bin/shader-replace-rx6000/old.dxil", "old");
    test
}

fn read(test: &Test, name: &str) -> Option<String> {
    fs::read_to_string(test.install.bin().join(name)).ok()
}

#[test]
fn the_rx_6000_engine_takes_the_place_of_an_older_one() {
    let test = with_older("start-package");
    let (url, sha) = package(&test, &PACKAGE);
    fetch(&test.install, &Script::default(), &[&url], &sha).unwrap();
    assert_eq!(read(&test, "jaxe-rx6000.exe").unwrap(), "new");
    assert_eq!(read(&test, "jaxe-rx6000.ver").unwrap(), "3");
    // Shaders of the two versions must not mix.
    let shaders = test.install.bin().join("shader-replace-rx6000");
    assert_eq!(in_folder(&shaders), ["a.dxil", "deep"]);
    assert_eq!(
        in_folder(&test.install.root),
        ["bin", "jaxe.ini", "jaxe.ps1"]
    );
}

#[test]
fn a_wrong_or_incomplete_package_changes_nothing() {
    let test = with_older("start-package-wrong");
    let (url, sha) = package(&test, &PACKAGE[1..]);
    let ui = Script::default();
    assert!(fetch(&test.install, &ui, &[&url], &sha).is_err());
    assert!(fetch(&test.install, &ui, &[&url], &"0".repeat(64)).is_err());
    assert_eq!(read(&test, "jaxe-rx6000.exe").unwrap(), "old");
    assert_eq!(read(&test, "jaxe-rx6000.ver").unwrap(), "2");
    let shaders = test.install.bin().join("shader-replace-rx6000");
    assert_eq!(in_folder(&shaders), ["old.dxil"]);
    assert_eq!(
        in_folder(&test.install.root),
        ["bin", "jaxe.ini", "jaxe.ps1"]
    );
}

#[test]
fn a_package_that_stops_half_way_counts_as_missing_and_keeps_the_older_shaders() {
    let test = with_older("start-package-half");
    // A folder in the engine's place, which a file cannot replace.
    let engine = test.install.rx6000_engine();
    fs::remove_file(&engine).unwrap();
    test.file("jaxe/bin/jaxe-rx6000.exe/x", "");
    let (url, sha) = package(&test, &PACKAGE);
    assert!(fetch(&test.install, &Script::default(), &[&url], &sha).is_err());
    assert_eq!(read(&test, "jaxe-rx6000.ver"), None);
    let shaders = test.install.bin().join("shader-replace-rx6000");
    assert_eq!(in_folder(&shaders), ["old.dxil"]);
}

fn look(test: &Test, ui: &Script, upscaler: &str) -> recovery::Recovery {
    let mut settings = test.settings();
    settings.set("Upscaler", upscaler);
    let hash = "A".repeat(64);
    let engine = test.install.engine();
    recovery::look(
        &test.ctx,
        ui,
        &settings,
        &Default::default(),
        &engine,
        &hash,
    )
    .unwrap()
}

/// A log with a full picture, and one of a start that only came to the device.
fn logs() -> (String, &'static str) {
    let frame =
        |n| format!("2026-01-01T10:00:0{n}Z  INFO jaxe_gpu::host: 60.0 fps, x, 2000 draws/frame\n");
    (
        format!(
            "2026-01-01T10:00:00Z INFO jaxe_hle::benchfly: play world confirmed\n{}",
            (0..3).map(frame).collect::<String>()
        ),
        "jaxe_gpu::session: boot stage=device elapsed_ms=9\n",
    )
}

#[test]
fn settings_that_worked_are_offered_once_after_a_failure() {
    let test = place("start-recovery");
    let before = test.settings();
    let (worked, failed) = logs();
    look(&test, &Script::default(), "FSR").complete(&worked, Some(0));
    look(&test, &Script::default(), "Off").complete(failed, Some(1));
    let ui = Script::answering(&[None]);
    assert_eq!(look(&test, &ui, "Off").retry, None);
    assert_eq!(ui.told().len(), 1);
    // Used up, though the player said no.
    assert_eq!(look(&test, &Script::default(), "Off").retry, None);

    look(&test, &Script::default(), "Off").complete(failed, Some(1));
    let retry = look(&test, &Script::answering(&[Some(0)]), "Off")
        .retry
        .unwrap();
    assert_eq!(retry.get("Upscaler"), "FSR");
    assert_eq!(test.settings().get("Upscaler"), before.get("Upscaler"));
}

#[test]
#[cfg(unix)]
fn settings_are_not_offered_when_the_offer_cannot_be_used_up() {
    use std::os::unix::fs::PermissionsExt;
    let test = place("start-recovery-readonly");
    let (worked, failed) = logs();
    look(&test, &Script::default(), "FSR").complete(&worked, Some(0));
    look(&test, &Script::default(), "Off").complete(failed, Some(1));
    let dir = test.install.logs().join("launcher");
    let allow = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    let found = look(&test, &Script::default(), "Off");
    allow(0o755);
    assert_eq!(found.retry, None);
}

#[test]
fn resuming_without_a_usable_file_says_so() {
    let test = place("start-recipe-none");
    let restore = || {
        let error = super::recipe::restore(&test.ctx, &test.settings(), &Default::default());
        let Err(Stop::Failed(lines)) = error else {
            panic!("it was resumed")
        };
        lines[0].english()
    };
    let none = restore();
    let long = "x".repeat(70_000);
    for content in ["", "{", "\u{0}\u{1}", &long] {
        test.file("jaxe/logs/launcher/last-play.json", content);
        assert_eq!(restore(), none, "{:.9}", content);
    }
    for content in [
        "[]",
        "{}",
        "7",
        r#"{"Version":1,"Identity":"x","Values":[]}"#,
    ] {
        test.file("jaxe/logs/launcher/last-play.json", content);
        assert_ne!(restore(), none, "{content}");
    }
}

#[test]
fn a_history_that_is_no_table_does_not_stop_a_start() {
    let test = place("start-history-odd");
    let log = test.install.logs().join("run-20260101-100000.log.err");
    let table = "jaxe/logs/launcher/play-history.csv";
    for content in ["", "\u{0}", "Run\r\n\"2026", "a,b\r\n1,2,3\r\n"] {
        test.file(table, content);
        super::history::began(&test.install, &log, "started", &plan());
        super::history::ended(&test.install, &log, Some(0), None);
        let now = fs::read_to_string(test.dir().join(table)).unwrap();
        assert!(
            now.contains("\"20260101-100000\",\"exited\",\"0\""),
            "{now}"
        );
    }
    // A folder in its place.
    fs::remove_file(test.dir().join(table)).unwrap();
    fs::create_dir_all(test.dir().join(table)).unwrap();
    super::history::began(&test.install, &log, "started", &plan());
}

#[test]
fn a_game_without_a_title_id_gets_no_files_in_the_folder_of_all_games() {
    let test = place("start-no-id");
    let data = test.dir().join("local/jaxe/data");
    let start = |how: How, answers: &[Option<usize>]| {
        let mut basis = basis(&test, test.settings());
        basis.title.id.clear();
        let ui = Script::answering(answers);
        let launch = basis.launch(&test.ctx, &ui, &how, plan()).unwrap().unwrap();
        assert_eq!(in_folder(&data), ["AB12"]);
        assert_eq!(launch.plan.game, plan().game);
    };
    start(How::new(Run::Play), &[]);
    let how = How {
        review: true,
        ..How::new(Run::Play)
    };
    start(how.clone(), &[Some(0)]);
    start(
        How {
            replay: true,
            ..how
        },
        &[Some(0)],
    );
    assert_eq!(fs::read_to_string(test.dir().join(SETTINGS)).unwrap(), FILE);
}

#[test]
fn story_quicksave_uses_the_deployed_menu_instead_of_the_requested_one() {
    let test = place("story");
    test.file("jaxe/mods/quicksave.dll", "story");
    test.change(&[("Mods", "On"), ("ModMenu", "On"), ("Multiplayer", "Off")])
        .unwrap();
    for deployed in [false, true] {
        let mut basis = basis(&test, test.settings());
        basis.addons.vise_wanted = true;
        basis.addons.menus.vise = deployed;
        let launch = basis
            .launch(&test.ctx, &Script::default(), &How::new(Run::Play), plan())
            .unwrap()
            .unwrap();
        assert_eq!(
            launch.env.text("JAXE_QUICKSAVE"),
            if deployed { "" } else { "1" }
        );
    }
}

#[test]
fn settings_log_names_only_deployed_mods_with_numeric_versions() {
    let test = place("deployed");
    let ui = Script::default();
    test.file("jaxe/addons/AddPandaMart/files/mods/legacy.asi", "phone");
    test.change(&[
        ("Mods", "On"),
        ("AddPandaMart", "On"),
        ("AddAutoUpdate", "Off"),
        ("ModMenu", "Off"),
    ])
    .unwrap();
    let live = test.install.root.join("mods/legacy.asi");
    for (tag, on, log) in [
        ("v7.1", true, true),
        ("v7.1", false, false),
        ("v8\r\nprivate", true, false),
        ("1234567", true, false),
    ] {
        test.file("jaxe/addons/AddPandaMart/version.txt", tag);
        let mut settings = test.settings();
        settings.set("AddPandaMart", if on { "On" } else { "Off" });
        let mut basis = basis(&test, settings.clone());
        basis.addons = crate::addons::prepare_offline(&test.install.root, &ui, &settings).unwrap();
        assert_eq!(live.exists(), on);
        let launch = basis
            .launch(&test.ctx, &ui, &How::new(Run::Play), plan())
            .unwrap()
            .unwrap();
        let notes = fs::read_to_string(
            test.install
                .logs()
                .join(format!("settings-{}.txt", launch.stamp)),
        )
        .unwrap();
        assert_eq!(notes.contains("deployed mod: PandaMart v7.1"), log);
        assert_eq!(notes.contains("deployed mod:"), log);
        assert!(!notes.contains("private"));
    }
}

#[test]
fn gpu_hang_before_any_good_run_offers_one_temporary_play() {
    let test = place("gpu-retry-once");
    test.change(&[("FrameRate", "60"), ("FrameGen", "XeSS 2x")])
        .unwrap();
    let before = test.settings();
    let (worked, _) = logs();
    let log = format!(
        "{worked}jaxe: host GPU failure: {}; device removed: GPU hung (0x887A0006)\n",
        "list; ".repeat(300)
    );
    look(&test, &Script::default(), "FSR").complete(&log, Some(1));
    let yes = Script::answering(&[Some(0)]);
    let accepted = look(&test, &yes, "FSR");
    assert_eq!(yes.told().len(), 1);
    let retry = accepted.retry.as_ref().unwrap();
    assert_eq!(retry.get("FrameRate"), "30");
    assert_eq!(retry.get("FrameGen"), "Off");
    assert_eq!(retry.get("AmdNrFgMode"), "Off");
    assert!(retry.get("Extra").ends_with("JAXE_DRIVING_TRIALS=0"));
    let plan = crate::launch::plan(
        &test.ctx,
        &crate::hardware::Hardware::default(),
        retry,
        Run::Play,
        None,
    );
    assert_eq!(plan.game.text("frame_rate"), "30");
    assert_eq!(plan.env.text("JAXE_DRIVING_TRIALS"), "0");
    accepted.complete(&log, Some(1));
    assert!(look(&test, &yes, "FSR").retry.is_none());
    assert_eq!(yes.told().len(), 1);
    assert_eq!(test.settings(), before);

    look(&test, &Script::default(), "FSR").complete(&log, Some(1));
    let no = Script::answering(&[None]);
    assert!(look(&test, &no, "FSR").retry.is_none());
    assert_eq!(no.told().len(), 1);
    assert!(look(&test, &yes, "FSR").retry.is_none());
    assert_eq!(test.settings(), before);
}

#[test]
fn busy_loading_frames_do_not_replace_working_settings() {
    let test = place("recovery-loading");
    let (worked, failed) = logs();
    look(&test, &Script::default(), "FSR").complete(&worked, Some(0));
    let (_, loading) = worked.split_once('\n').unwrap();
    look(&test, &Script::default(), "Off").complete(loading, Some(1));
    look(&test, &Script::default(), "Off").complete(failed, Some(1));
    let yes = Script::answering(&[Some(0)]);
    let retry = look(&test, &yes, "Off").retry.unwrap();
    assert_eq!(retry.get("Upscaler"), "FSR");
    assert_eq!(yes.told().len(), 1);
}

#[test]
fn removal_after_play_keeps_only_the_prior_working_profile() {
    let test = place("recovery-removal");
    let (worked, _) = logs();
    look(&test, &Script::default(), "FSR").complete(&worked, Some(0));
    let lost = format!(
        "{worked}2026-01-01T10:00:10Z WARN jaxe_gpu::stall:   stall: relay: 258 lists, completed before landing graphics 10, compute UINT64_MAX (removal signal)\n"
    );
    look(&test, &Script::default(), "Off").complete(&lost, Some(1));
    let yes = Script::answering(&[Some(0)]);
    let retry = look(&test, &yes, "Off").retry.unwrap();
    assert_eq!(retry.get("Upscaler"), "FSR");
    assert_eq!(retry.get("FrameGen"), test.settings().get("FrameGen"));
    assert!(look(&test, &yes, "Off").retry.is_none());
    assert_eq!(yes.told().len(), 1);
}

#[test]
fn managed_proxy_retry_is_temporary_and_cancelled_if_the_file_changes() {
    let test = place("proxy-retry");
    test.change(&[("FrameGen", "FSR 2x"), ("FrameRate", "60")])
        .unwrap();
    let before = test.settings();
    let ini = test.file("jaxe/bin/OptiScaler.ini", "configuration");
    let mark = crate::files::sha256(&ini).unwrap();
    test.file("jaxe/bin/OptiScaler.jaxe", &mark);
    test.file("jaxe/optiscaler/OptiScaler.dll", "synthetic");
    test.file("jaxe/bin/winmm.dll", "synthetic");
    let log = "jaxe: unhandled exception 0xe06d7363 at KERNELBASE.dll+0x11 bad_optional_access\n  #2 winmm.dll+0x4e21e";
    look(&test, &Script::default(), "FSR").complete(log, Some(1));
    let yes = Script::answering(&[Some(0)]);
    let accepted = look(&test, &yes, "FSR");
    assert_eq!(accepted.retry.as_ref().unwrap().get("FrameGen"), "Off");
    assert_eq!(accepted.retry.as_ref().unwrap().get("FrameRate"), "60");
    accepted.complete(log, Some(1));
    assert!(look(&test, &yes, "FSR").retry.is_none());
    look(&test, &Script::default(), "FSR").complete(log, Some(1));
    test.file("jaxe/bin/winmm.dll", "user changed");
    assert!(look(&test, &yes, "FSR").retry.is_none());
    assert_eq!(yes.told().len(), 1);
    assert_eq!(test.settings(), before);
}

#[test]
fn matching_breakpoint_offers_one_launch_without_mods_and_keeps_preferences() {
    let test = place("clean-retry");
    test.change(&[("Mods", "On"), ("FrameGen", "FSR 2x"), ("ModMenu", "On")])
        .unwrap();
    let before = test.settings();
    let log = "jaxe: unhandled exception 0x80000003 at jaxe-image-abc.dll+0x55aa57a\n  #0 jaxe-image-abc.dll+0x55aa57a\n  #1 jaxe-image-abc.dll+0x69dfa\n  #2 jaxe-image-abc.dll+0x4fac3d7";
    look(&test, &Script::default(), "FSR").complete(log, Some(1));
    let no = look(&test, &Script::answering(&[Some(1)]), "FSR");
    assert!(!no.clean_play && no.retry.is_none());
    assert!(look(&test, &Script::default(), "FSR").retry.is_none());
    no.complete(log, Some(1));
    let accepted = look(&test, &Script::answering(&[Some(0)]), "FSR");
    assert!(accepted.clean_play);
    for key in ["Mods", "ModMenu", "Kerosene", "FrameGen", "AmdNrFgMode"] {
        assert_eq!(accepted.retry.as_ref().unwrap().get(key), "Off");
    }
    accepted.complete(log, Some(1));
    assert!(look(&test, &Script::default(), "FSR").retry.is_none());
    assert_eq!(test.settings(), before);
}

#[test]
fn custom_radio_retry_only_disables_the_menu_and_only_once() {
    let test = place("radio-retry");
    test.change(&[("ModMenu", "On"), ("FrameGen", "FSR 2x"), ("Mods", "On")])
        .unwrap();
    let before = test.settings();
    let log = "jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: test)\n  #0 d3d11.dll+0xf94b\n  #1 d3d11.dll+0xea51\n  #2 d3d11.dll+0xd899\n  #3 d3d11.dll+0x819be\n  #4 gta6-custom-radio.asi+0x10930b";
    let yes = Script::answering(&[Some(0)]);
    look(&test, &Script::default(), "FSR").complete(log, Some(1));
    let accepted = look(&test, &yes, "FSR");
    assert!(accepted.clean_play);
    let temporary = accepted.retry.as_ref().unwrap();
    assert_eq!(temporary.get("ModMenu"), "Off");
    assert_eq!(temporary.get("FrameGen"), "FSR 2x");
    assert_eq!(temporary.get("Mods"), "On");
    accepted.complete(log, Some(1));
    assert!(look(&test, &yes, "FSR").retry.is_none());
    assert_eq!(test.settings(), before);
    test.change(&[("ModMenu", "Off")]).unwrap();
    look(&test, &Script::default(), "FSR").complete(log, Some(1));
    assert!(look(&test, &yes, "FSR").retry.is_none());
}
