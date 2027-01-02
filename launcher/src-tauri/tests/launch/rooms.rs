//! The installs the plans are made for.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jaxe_launcher::cli::Options;
use jaxe_launcher::ctx::{Ctx, NoWindow};
use jaxe_launcher::hardware::Hardware;
use jaxe_launcher::ini::Document;
use jaxe_launcher::install::Install;
use jaxe_launcher::launch::{Run, Surroundings, plan_in};
use jaxe_launcher::settings::Settings;
use jaxe_launcher::testing;
use serde_json::{Value, json};

use super::cases::SCREEN;

const FLARES: &str = "MZ...lens_flare_intensity...JAXE_STARBURST...";
const TITLE: &str = "7A3B";
const PROGRAM: &str = "Game.exe";

pub struct Room {
    install: PathBuf,
    local: PathBuf,
    title: bool,
}

impl Room {
    pub fn ctx(&self, options: &Options) -> Arc<Ctx> {
        let install = Install::new(self.install.clone(), self.local.clone());
        Ctx::new(install, options.clone(), Box::new(NoWindow))
    }

    /// The game's folder, where there is one.
    pub fn game(&self) -> Option<PathBuf> {
        self.title.then(|| self.local.join("game"))
    }

    pub fn json(&self) -> Value {
        json!({
            "root": self.install,
            "data": self.local.join("jaxe").join("data"),
            "cache": self.local.join("jaxe").join("cache"),
            "title": if self.title { TITLE } else { "" },
            "exe": if self.title { PROGRAM } else { "" },
        })
    }
}

/// Removed afterwards.
pub struct Rooms {
    dir: PathBuf,
    pub list: Vec<Room>,
}

impl Drop for Rooms {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// In the order of the constants in `cases.rs`.
pub fn make(pc: &Hardware) -> Rooms {
    let dir = std::env::temp_dir().join(format!("jaxe-launch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut rooms = Rooms {
        dir: testing::real(&dir),
        list: vec![],
    };
    let version = ("version.txt", "\u{feff}2026.12.24.1\r\n");
    let engine = ("bin/jaxe.exe", FLARES);
    rooms.add(false, &[version, engine]);
    // The RX 6000 shader package, and everything that is looked for beside it.
    let rooms_own = [
        ("version.txt", "2026.12.09.1"),
        engine,
        ("bin/jaxe-rx6000.exe", "MZ"),
        ("bin/jaxe-rx6000.ver", " 3\r\n"),
        ("vise-patched/vise_core.dll", ""),
        ("logs/dred-once", ""),
        ("bench/card-times", ""),
    ];
    rooms.add(false, &rooms_own);
    // An older RX 6000 package, a current engine without lens effects, and no version.
    let old = [
        ("bin/jaxe.exe", "MZ lens_flare_intensity"),
        ("bin/jaxe-rx6000.exe", "MZ JAXE_STARBURST"),
        ("bin/jaxe-rx6000.ver", "2"),
    ];
    rooms.add(false, &old);
    rooms.add(true, &[version, engine]);
    let history = rooms.dir.join(format!("3/local/jaxe/data/{TITLE}/history"));
    write(&history.join("next-route.txt"), "");
    let game = rooms.dir.join("3/local/game");
    write(&game.join(PROGRAM), "the game");
    let config =
        format!(r#"<Game><TitleId>{TITLE}</TitleId><Executable Name="{PROGRAM}" Id="G"/></Game>"#);
    write(&game.join("MicrosoftGame.Config"), &config);

    // Two benchmark runs decide about the CPU balancing. The first run's key is the one a benchmark plan asks for.
    let key = key(&rooms.list[0], pc);
    let known = |more: Value| {
        let mut saved = json!({ "Key": key.to_uppercase() });
        saved
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        saved.to_string()
    };
    for saved in [
        known(json!({ "Enabled": false })),
        // Windows PowerShell writes a byte-order mark.
        format!("\u{feff}{}", known(json!({ "Enabled": false }))),
        known(json!({ "Enabled": true })),
        known(json!({ "camera": "Detached-v2", "Fps": 61.5, "Low": 44 })),
        known(json!({ "Fps": 61.5, "Low": 44 })),
        json!({ "Key": "another PC", "Enabled": false }).to_string(),
        "{ broken".to_owned(),
    ] {
        rooms.add(false, &[version, engine, ("logs/cpu-balance.json", &saved)]);
    }
    rooms
}

impl Rooms {
    fn add(&mut self, title: bool, files: &[(&str, &str)]) {
        let dir = self.dir.join(self.list.len().to_string());
        let room = Room {
            install: dir.join("jaxe"),
            local: dir.join("local"),
            title,
        };
        for (name, text) in files {
            write(&room.install.join(name), text);
        }
        self.list.push(room);
    }
}

fn key(room: &Room, pc: &Hardware) -> String {
    let around = Surroundings {
        screen: SCREEN,
        ..Surroundings::default()
    };
    let settings = Settings::read(&Document::parse(""));
    let run = Run::Bench { custom: false };
    let plan = plan_in(
        &room.ctx(&Options::default()),
        pc,
        &settings,
        run,
        None,
        &around,
    );
    plan.bench.unwrap().trial.unwrap().key
}
