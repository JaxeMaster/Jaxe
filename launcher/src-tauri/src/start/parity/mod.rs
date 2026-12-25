//! Runs the PowerShell launcher's own functions (through `tools/start.ps1`) beside this launcher's on twins of the same
//! made-up folders, and compares what both decide and leave. They need PowerShell: `JAXE_PWSH`, `pwsh` or
//! `powershell.exe`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::cli::Options;
use crate::ctx::{Ctx, NoWindow};
use crate::files::TempDir;
use crate::hardware::{CpuLayout, Gen, Hardware};
use crate::install::Install;
use crate::launch::Run;
use crate::pairs::Pairs;
use crate::schema::schema;
use crate::settings::Settings;
use crate::testing;
use crate::{ini, saves};

mod engine;
mod history;
mod launch;
mod settings;

/// Asks PowerShell about all cases at once: it takes a second to start.
fn ask(cases: &[Value]) -> Vec<Value> {
    let dir = TempDir::new("start-parity").unwrap();
    let (list, out) = (dir.path().join("cases.json"), dir.path().join("out.json"));
    fs::write(&list, serde_json::to_vec(cases).unwrap()).unwrap();
    let args = [
        "-Cases",
        list.to_str().unwrap(),
        "-Out",
        out.to_str().unwrap(),
    ];
    testing::script("start.ps1", &args);
    let answers: Vec<Value> = serde_json::from_slice(&fs::read(out).unwrap()).unwrap();
    assert_eq!(answers.len(), cases.len());
    answers
}

/// The same choices in every run, but no pattern in them.
struct Dice(u64);

impl Dice {
    fn next(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % sides
    }

    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.next(of.len())]
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.next(100) < percent
    }
}

fn pairs(list: impl IntoIterator<Item = (impl ToString, impl ToString)>) -> Value {
    let list = list
        .into_iter()
        .map(|(k, v)| json!([k.to_string(), v.to_string()]));
    list.collect()
}

fn from(value: &Value) -> Pairs {
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let list = value.as_array().unwrap();
    list.iter()
        .map(|pair| (text(&pair[0]), text(&pair[1])))
        .collect()
}

/// PowerShell 7 ends lines as the system does, and writes no byte-order mark.
fn text(path: &Path) -> Option<String> {
    let text = ini::decode_text(&fs::read(path).ok()?);
    Some(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

fn defaults(changes: &[(&str, &str)]) -> Settings {
    let mut settings = Settings::read(&ini::Document::decode(b""));
    for (key, value) in changes {
        settings.set(key, value);
    }
    settings
}

fn hardware(gpu: &str, generation: Gen, vram_gb: u32, ram_gb: u32) -> Hardware {
    Hardware {
        gpu: gpu.to_owned(),
        generation,
        vram_gb,
        ram_gb,
        cpu: "Test CPU".to_owned(),
        cpu_vendor: "TestVendor".to_owned(),
        threads: 16,
        cpu_layout: Some(CpuLayout {
            cores: 8,
            fast: 4,
            fast_threads: 8,
            classes: 2,
            ..CpuLayout::default()
        }),
        ..Hardware::default()
    }
}

/// `$hw`.
fn told(hw: &Hardware) -> Value {
    json!({
        "Gpu": hw.gpu, "Gen": serde_json::to_value(hw.generation).unwrap(), "VramGB": hw.vram_gb, "RamGB": hw.ram_gb,
        "Cpu": hw.cpu, "CpuVendor": hw.cpu_vendor, "Threads": hw.threads, "IsAMD": hw.is_amd,
        "CpuLayout": { "Cores": 8, "Fast": 4, "FastThreads": 8, "Classes": 2 },
    })
}

/// An install with a game.
struct Place {
    dir: TempDir,
}

impl Place {
    fn new(name: &str) -> Self {
        let dir = TempDir::new(name).unwrap();
        let place = Self { dir };
        place.file("jaxe/jaxe.ps1", "");
        place.file("jaxe/jaxe.ini", "Theme=Red\r\n");
        place.file("jaxe/bin/jaxe.exe", "engine lens_flare_intensity");
        place.file("game/Game.exe", "game");
        place.file(
            "game/MicrosoftGame.Config",
            r#"<Game><Executable Name="Game.exe"/><TitleId>AB12</TitleId></Game>"#,
        );
        place
    }

    fn at(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn file(&self, path: &str, content: &str) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn ctx(&self, options: Options) -> Arc<Ctx> {
        let install = Install::new(self.at("jaxe"), self.at("local"));
        let ctx = Ctx::new(install, options, Box::new(NoWindow));
        ctx.machine.set(hardware("Test GPU", Gen::Other, 16, 32));
        ctx.change(&[("GameDir", self.at("game").to_str().unwrap())])
            .unwrap();
        ctx
    }
}

/// What every case tells PowerShell about an install.
fn case(ctx: &Ctx, kind: &str, settings: &Settings, more: Value) -> Value {
    let mut case = json!({
        "kind": kind,
        "root": ctx.install.root,
        "data": saves::data_root(ctx),
        "cache": ctx.install.cache(settings),
        "account": saves::account(ctx),
        "identities": saves::identity_list(ctx),
        "settings": pairs(settings.iter()),
        "hardware": told(&ctx.machine.get()),
    });
    case.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    case
}

/// Settings with the game of a place.
fn at_game(place: &Place, changes: &[(&str, &str)]) -> Settings {
    let mut settings = defaults(changes);
    settings.set("GameDir", place.at("game").to_str().unwrap());
    settings
}
