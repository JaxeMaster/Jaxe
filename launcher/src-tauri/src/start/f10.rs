//! What the player changed in the game's F10 menu on its way into a start and into `jaxe.ini`, also when that file is
//! missing or in use. Which changes count is compared with `jaxe.ps1` in `parity::settings`.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use crate::cli::Options;
use crate::ctx::{Ctx, NoWindow};
use crate::hardware::Hardware;
use crate::install::Install;
use crate::launch::{self, Run};
use crate::schema::schema;
use crate::testing::Test;
use crate::ui::Script;

use super::command::Launch;
use super::run::{How, after_f10};
use super::tests::{SETTINGS, basis, place, plan};
use super::{game_settings, sync_from_game};

const WROTE: &str = "local/jaxe/data/AB12/launcher-wrote.ini";

/// The launcher wrote the default field of view, and F10 made 1.1 of it.
fn changed_in_f10(name: &str) -> Test {
    let test = place(name);
    test.machine.set(Hardware::default());
    test.change(&[("CameraFov", "Default")]).unwrap();
    test.file(WROTE, "fov_scale=default\r\npick_CameraFov=Default\r\n");
    test
}

fn read(test: &Test, path: &str) -> String {
    fs::read_to_string(test.dir().join(path)).unwrap()
}

/// A Play from the sync to the files, with the plan's field of view as the settings say.
fn start(test: &Test) -> Launch {
    let (settings, unsaved) = after_f10(test, &test.settings());
    let mut plan = plan();
    plan.game.set("fov_scale", settings.get("CameraFov"));
    let mut basis = basis(test, settings);
    basis.unsaved = unsaved;
    let how = How::new(Run::Play);
    let launch = basis.launch(&test.ctx, &Script::default(), &how, plan);
    launch.unwrap().unwrap()
}

/// Something is in the way of `jaxe.ini`, which can then not be written, or not even be read.
struct Blocked {
    test: Test,
    ini: Vec<u8>,
    way: PathBuf,
}

impl Blocked {
    fn new(test: Test, readable: bool) -> Self {
        let path = test.install.ini();
        let ini = fs::read(&path).unwrap();
        let way = if readable {
            path.with_extension(format!("ini.{}.tmp", std::process::id()))
        } else {
            fs::remove_file(&path).unwrap();
            path
        };
        fs::create_dir(&way).unwrap();
        Self { test, ini, way }
    }

    fn end(self) -> Test {
        fs::remove_dir(&self.way).unwrap();
        fs::write(self.test.install.ini(), &self.ini).unwrap();
        self.test
    }
}

#[test]
fn without_jaxe_ini_a_change_makes_one_with_all_settings() {
    let test = changed_in_f10("f10-missing");
    fs::remove_file(test.install.ini()).unwrap();
    // The launcher finds the game beside it.
    for name in ["Game.exe", "MicrosoftGame.Config"] {
        fs::copy(test.dir().join("game").join(name), test.dir().join(name)).unwrap();
    }
    sync_from_game(&test);
    let settings = test.settings();
    assert_eq!(settings.get("CameraFov"), "1.1");
    assert_eq!(settings.get("GameDir"), test.dir().to_str().unwrap());
    let ini = read(&test, "jaxe/jaxe.ini");
    assert_eq!(ini.lines().count(), schema().defaults.len());
    let (name, news) = test.events().pop().unwrap();
    assert_eq!(name, "settings-changed");
    assert_eq!(news["values"]["CameraFov"], "1.1");
}

#[test]
fn a_change_that_jaxe_ini_cannot_take_counts_for_the_start_and_is_taken_over_later() {
    for readable in [true, false] {
        let test = changed_in_f10(&format!("f10-blocked-{readable}"));
        let blocked = Blocked::new(test, readable);
        // Also at a second start without the file.
        for _ in 0..2 {
            let launch = start(&blocked.test);
            assert_eq!(launch.settings.get("CameraFov"), "1.1", "{readable}");
            let file = read(&blocked.test, SETTINGS);
            assert!(file.contains("fov_scale = 1.1\r\n"), "{file}");
            // The rest is noted as at any start.
            let wrote = read(&blocked.test, WROTE);
            assert!(wrote.contains("frame_gen=off\r\n"), "{wrote}");
        }
        let test = blocked.end();
        assert_eq!(test.settings().get("CameraFov"), "Default");
        sync_from_game(&test);
        assert_eq!(test.settings().get("CameraFov"), "1.1", "{readable}");
    }
}

#[test]
fn a_change_that_is_found_while_writing_does_not_end_the_start_when_jaxe_ini_is_in_use() {
    let test = place("f10-late");
    test.file(SETTINGS, "[a]\r\ntexture_detail = 2 levels down\r\n");
    test.file(
        WROTE,
        "texture_detail=full\r\npick_D_texture_detail=Profile\r\n",
    );
    let start = |test: &Test| {
        let mut plan = plan();
        plan.game.set("texture_detail", "full");
        let how = How::new(Run::Play);
        let basis = basis(test, test.settings());
        let launch = basis.launch(&test.ctx, &Script::default(), &how, plan);
        launch.unwrap().unwrap().plan.game
    };
    let blocked = Blocked::new(test, true);
    let game = start(&blocked.test);
    assert_eq!(game.text("texture_detail"), "2 levels down");
    let test = blocked.end();
    assert_eq!(test.settings().get("D_texture_detail"), "Profile");
    let game = start(&test);
    assert_eq!(game.text("texture_detail"), "2 levels down");
    let settings = test.settings();
    assert_eq!(settings.get("D_texture_detail"), "2 levels down");
}

#[test]
fn a_start_takes_over_f10_and_leaves_other_changes_for_the_next_one() {
    let test = changed_in_f10("f10-beside");
    let before = test.settings();
    // The window took over F10's change first, and something was changed while the add-ons were set up.
    sync_from_game(&test);
    let elsewhere = [
        ("Engine", "RX 6000 build"),
        ("Multiplayer", "On"),
        ("Overlay", "On"),
        ("Extra", "JAXE_VSYNC=1"),
        ("GameDir", "D:\\Other"),
    ];
    test.change(&elsewhere).unwrap();
    // The start did this itself.
    test.change(&[("CacheDir", "E:\\jaxe-cache")]).unwrap();
    let (settings, unsaved) = after_f10(&test, &before);
    assert_eq!(settings.get("CameraFov"), "1.1");
    assert_eq!(settings.get("CacheDir"), "E:\\jaxe-cache");
    assert_eq!(unsaved, [""; 0]);
    for (key, now) in elsewhere {
        assert_eq!(settings.get(key), before.get(key), "{key}");
        assert_eq!(test.settings().get(key), now, "{key}");
    }
}

#[test]
fn an_upscaler_picked_in_f10_runs_in_this_start() {
    // F10 has one line for FSR: off is the game's own upscaler, a version is FSR.
    let cases = [
        ("FSR", "off", "Game", "Auto"),
        ("XeSS", "4.1", "FSR", "4.1 (FSR 4)"),
        ("XeSS", "3.1", "FSR", "3.1 (FSR 3)"),
        // Only the version went back to the default.
        ("XeSS", "default", "XeSS", "Auto"),
    ];
    for (n, (own, picked, upscaler, version)) in cases.into_iter().enumerate() {
        for beside in [false, true] {
            let test = place(&format!("f10-upscaler-{n}-{beside}"));
            test.machine.set(Hardware::default());
            test.change(&[("Upscaler", own), ("FsrVersion", "Auto")])
                .unwrap();
            test.file(SETTINGS, format!("[a]\r\nfsr_version = {picked}\r\n"));
            let wrote =
                format!("fsr_version=fsr4\r\npick_FsrVersion=Auto\r\npick_Upscaler={own}\r\n");
            test.file(WROTE, wrote);
            let before = test.settings();
            if beside {
                // The window came to the front and took it over first.
                sync_from_game(&test);
            }
            let (settings, unsaved) = after_f10(&test, &before);
            assert_eq!(unsaved, [""; 0]);
            for settings in [&settings, &test.settings()] {
                let picks = [settings.get("Upscaler"), settings.get("FsrVersion")];
                assert_eq!(picks, [upscaler, version], "{own} and {picked}, {beside}");
            }
            let runs = |settings| {
                let plan = launch::plan(&test, &Hardware::default(), settings, Run::Play, None);
                (plan.env.text("JAXE_UPSCALER").to_owned(), plan.summary)
            };
            let mut wanted = before;
            wanted.set("Upscaler", upscaler);
            wanted.set("FsrVersion", version);
            assert_eq!(runs(&settings), runs(&wanted), "{own} and {picked}");
        }
    }
}

#[test]
fn what_the_command_line_sets_for_one_start_stays_and_is_not_saved() {
    let test = changed_in_f10("f10-once");
    let picks = [("Profile", "Low end"), ("ModMenu", "Off")];
    test.change(&picks).unwrap();
    let start = |options: Options| {
        let install = Install::new(test.install.root.clone(), test.dir().join("local"));
        let ctx = Ctx::new(install, options, Box::new(NoWindow));
        ctx.machine.set(Hardware::default());
        after_f10(&ctx, &ctx.settings()).0
    };
    let settings = start(Options {
        rx6700_test: true,
        ..Options::default()
    });
    assert_eq!(settings.get("Profile"), "RX 6000");
    assert_eq!(settings.get("ModMenu"), "On");
    assert_eq!(settings.get("CameraFov"), "1.1");
    let settings = start(Options {
        no_gui: true,
        irradiance_limit: true,
        ..Options::default()
    });
    assert_eq!(settings.get("Engine"), "Newest");
    assert_eq!(settings.get("Profile"), "Low end");
    let saved = test.settings();
    assert_eq!(saved.get("Profile"), "Low end");
    assert_eq!(saved.get("Engine"), "Auto");
    assert_eq!(saved.get("CameraFov"), "1.1");
}

#[test]
fn a_sync_waits_until_a_start_has_written_both_files() {
    let test = changed_in_f10("f10-both");
    let files = game_settings::hold();
    let ctx = test.ctx.clone();
    let sync = std::thread::spawn(move || sync_from_game(&ctx));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(test.settings().get("CameraFov"), "Default");
    // What the start wrote is no change from F10.
    test.file(WROTE, "fov_scale=1.1\r\npick_CameraFov=Default\r\n");
    drop(files);
    sync.join().unwrap();
    assert_eq!(test.settings().get("CameraFov"), "Default");
}

#[test]
fn the_latest_upscaler_or_taa_edit_wins_across_f10_and_play() {
    let test = place("fsr");
    test.machine.set(Hardware::default());
    test.change(&[
        ("Upscaler", "FSR"),
        ("FsrVersion", "Auto"),
        ("FrameGen", "Off"),
        ("Taa", "Default"),
    ])
    .unwrap();
    let play = || {
        let (settings, unsaved) = after_f10(&test, &test.settings());
        assert!(unsaved.is_empty());
        let plan = launch::plan(&test, &Hardware::default(), &settings, Run::Play, None);
        basis(&test, settings)
            .launch(&test.ctx, &Script::default(), &How::new(Run::Play), plan)
            .unwrap()
            .unwrap()
    };
    test.file(
        WROTE,
        "fsr_version=4.1\r\npick_FsrVersion=Auto\r\npick_Upscaler=Profile\r\npick_Taa=Default\r\n",
    );
    test.file(SETTINGS, "fsr_version = off\r\n");
    assert_eq!(play().env.text("JAXE_UPSCALER"), "fsr");
    assert!(!read(&test, SETTINGS).contains("fsr_version = off"));
    assert!(read(&test, WROTE).contains("pick_Taa=Default"));
    test.file(SETTINGS, "fsr_version = off\r\n");
    assert_eq!(play().env.text("JAXE_UPSCALER"), "off");
    assert_eq!(test.settings().get("Upscaler"), "Game");
    test.file(SETTINGS, "fsr_version = 3.1\r\n");
    test.change(&[("Taa", "Off")]).unwrap();
    assert_eq!(play().plan.game.text("taa"), "0");
    test.file(SETTINGS, "fsr_version = 3.1\r\n");
    sync_from_game(&test);
    let noted = read(&test, WROTE);
    for line in [
        "fsr_version=3.1",
        "pick_Upscaler=FSR",
        "pick_FsrVersion=3.1 (FSR 3)",
        "pick_Taa=Default",
    ] {
        assert!(noted.lines().any(|entry| entry == line), "{line}");
    }
    let launch = play();
    assert_eq!(launch.plan.game.text("taa"), "default");
    assert_eq!(launch.plan.game.text("fsr_version"), "3.1");
    assert_eq!(launch.env.text("JAXE_UPSCALER"), "fsr");
    assert!(read(&test, "jaxe/jaxe.ini").contains("Taa=Default"));
}

#[test]
fn all_fov_steps_and_low_caps_round_trip_through_f10_and_the_launch_plan() {
    let test = place("f10-steps");
    test.machine.set(Hardware::default());
    let mut values = vec!["Default".to_owned()];
    for n in (80..=200).step_by(5) {
        let scale = f64::from(n) / 100.0;
        values.push(if n % 10 == 0 {
            format!("{scale:.1}")
        } else {
            format!("{scale:.2}")
        });
    }
    assert_eq!(schema().choices("CameraFov"), values.as_slice());
    for (key, line, initial, was, picks) in [
        ("CameraFov", "fov_scale", "1.0", "1.0", values),
        (
            "FrameRate",
            "frame_rate",
            "60",
            "60",
            vec!["15".into(), "20".into()],
        ),
    ] {
        for pick in picks {
            let value = pick.to_ascii_lowercase();
            assert!(schema().accept(key, &pick).is_some());
            test.change(&[(key, initial)]).unwrap();
            test.file(WROTE, &format!("{line}={was}\r\npick_{key}={initial}\r\n"));
            test.file(SETTINGS, &format!("{line} = {value}\r\n"));
            sync_from_game(&test);
            assert_eq!(test.settings().get(key), pick);
            assert_eq!(launch::preview(&test.ctx).game.text(line), value);
        }
    }
}

#[test]
fn lighting_edits_round_trip_and_a_newer_launcher_choice_wins() {
    let test = place("f10-lighting");
    test.machine.set(Hardware::default());
    for (saved, value, pick) in [
        ("high", "off", "off"),
        ("off", "low", "low"),
        ("low", "medium", "medium"),
        ("medium", "high", "high"),
        ("high", "default", "Profile"),
    ] {
        test.change(&[("D_screen_lighting", saved)]).unwrap();
        test.file(
            WROTE,
            format!("screen_lighting={saved}\r\npick_D_screen_lighting={saved}\r\n"),
        );
        test.file(SETTINGS, format!("screen_lighting = {value}\r\n"));
        sync_from_game(&test);
        assert_eq!(test.settings().get("D_screen_lighting"), pick);
        let note = read(&test, WROTE);
        assert!(
            note.lines()
                .any(|l| l == format!("pick_D_screen_lighting={pick}"))
        );
        sync_from_game(&test);
        assert_eq!(read(&test, WROTE), note);
    }
    test.change(&[("D_screen_lighting", "low")]).unwrap();
    test.file(SETTINGS, "screen_lighting = medium\r\n");
    sync_from_game(&test);
    assert_eq!(test.settings().get("D_screen_lighting"), "low");
}

#[test]
fn unlisted_f10_edits_survive_two_starts_but_not_a_preset_change() {
    let test = place("f10-preset");
    test.change(&[("Profile", "High end")]).unwrap();
    let files = game_settings::Files::new(&test.dir().join("local/jaxe/data"), "AB12");
    let hw = Hardware::default();
    let rules = game_settings::Rules {
        hardware: &hw,
        tune: false,
        window: false,
        old_engine: false,
        unsaved: &[],
    };
    let mut settings = test.settings();
    let write = |settings: &mut crate::settings::Settings| {
        let mut game = crate::pairs::Pairs::default();
        game.set("tex_lod_scale_global", "1.5");
        game.set("local_shadow_quality", "medium");
        files
            .write(&test, &mut game, settings, &rules, false)
            .unwrap();
        game
    };
    write(&mut settings);
    test.file(
        SETTINGS,
        "tex_lod_scale_global = 2\r\nlocal_shadow_quality = high\r\n",
    );
    for _ in 0..2 {
        let game = write(&mut settings);
        assert_eq!(game.text("tex_lod_scale_global"), "2");
        assert_eq!(game.text("local_shadow_quality"), "high");
        assert!(
            read(&test, WROTE)
                .lines()
                .any(|v| v == "tex_lod_scale_global=1.5")
        );
    }
    settings.set("Profile", "Low end");
    let game = write(&mut settings);
    assert_eq!(game.text("tex_lod_scale_global"), "1.5");
    assert_eq!(game.text("local_shadow_quality"), "medium");
}
