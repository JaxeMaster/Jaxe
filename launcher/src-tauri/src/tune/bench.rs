//! `Start-Benchmark`: one start of the game with fixed settings, scored once its drive is over.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::game::{Engine, Game, wait};
use super::score;
use crate::ctx::Ctx;
use crate::files;
use crate::launch::Run;
use crate::settings::Settings;
use crate::start::{self, How};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Ui};

/// `$BenchPreset`: Series X graphics as the profile has them, 1080p with FSR 4 at native size, 60 fps, and nothing
/// that differs from PC to PC. Without the cap the menus ran at about 1000 fps and the driver removed the device.
pub const PRESET: [(&str, &str); 54] = [
    ("Profile", "High end"),
    ("Console", "Series X"),
    ("Resolution", "1080p"),
    ("Upscaler", "FSR"),
    ("UpscaleQuality", "Native"),
    ("FsrVersion", "4.1 (FSR 4)"),
    ("Taa", "Default"),
    ("FrameRate", "60"),
    ("FrameGen", "Off"),
    ("AntiLag", "Off"),
    ("Hdr", "Off"),
    ("Ultrawide", "Off"),
    ("Window", "Borderless"),
    ("RayTracing", "Profile"),
    ("MemoryManagement", "Auto"),
    ("StreamBudget", "Auto"),
    ("Vignette", "Off"),
    ("DepthOfField", "Off"),
    ("SpeckleFilter", "Off"),
    ("HeatHaze", "Off"),
    ("ModMenu", "Off"),
    ("Kerosene", "Off"),
    ("Multiplayer", "Off"),
    ("Overlay", "Off"),
    ("D_full_size_glass", "Profile"),
    ("D_full_size_water", "Profile"),
    ("D_texture_detail", "Profile"),
    ("D_texture_streaming_quality", "Profile"),
    ("D_lod_scale", "Profile"),
    ("D_grass_lod", "Profile"),
    ("D_small_cull_threshold", "Profile"),
    ("D_directional_shadow_quality", "Profile"),
    ("D_reflection_quality", "Profile"),
    ("D_global_illumination_quality", "Profile"),
    ("D_volumetrics_quality", "Profile"),
    ("D_particle_quality", "Profile"),
    ("D_hair_gpu_memory_budget", "Profile"),
    ("D_rt_directional_shadows", "Profile"),
    ("D_rt_dynamic_shadows", "Profile"),
    ("D_motion_blur", "off"),
    ("D_upscaler_sharpening", "Profile"),
    ("D_lens_flare_intensity", "Profile"),
    ("D_exposure", "Profile"),
    ("DrawDistance", "100%"),
    ("CrowdDensity", "100%"),
    ("TrafficDensity", "100%"),
    ("AmdNrEnabled", "Off"),
    ("AmdNrFgMode", "Off"),
    ("AmdNrRuntime", "Off"),
    ("AmdNrRayRegen", "Off"),
    ("AmdNrRtgi", "Off"),
    ("AmdNrGi", "Off"),
    ("AmdNrLook", "Off"),
    ("AmdNrFsr4Fast", "Off (Stock)"),
];

/// How long the drive may take, and how long the engine may take to show up as running.
const LONGEST: Duration = Duration::from_secs(25 * 60);
const STARTING: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(2);

/// Test runs only: `D_x=v;D_y=w` measures single settings against the preset.
const OWN_SETTINGS: &str = "JAXE_BENCH_SET";

/// Whether `Confirm-Rx6000Bench` asks: the drive needs the newest engine, which is not the one these cards play on.
pub fn needs_consent(settings: &Settings) -> bool {
    settings.is("Engine", "RX 6000 build")
}

/// The settings of the run, which are never saved, and what kind of run they make it.
pub fn settings(saved: &Settings, own: &str) -> (Settings, Run) {
    let mut settings = saved.clone();
    for (key, value) in PRESET {
        settings.set(key, value);
    }
    for (key, value) in own
        .split(';')
        .filter_map(|entry| entry.trim_start().split_once('='))
    {
        let known = settings
            .iter()
            .map(|(k, _)| k)
            .find(|k| k.eq_ignore_ascii_case(key));
        if let Some(key) = known {
            settings.set(key, value.trim());
        }
    }
    let custom = !own.is_empty();
    (settings, Run::Bench { custom })
}

pub fn run(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done {
    let own = std::env::var(OWN_SETTINGS).unwrap_or_default();
    let (settings, run) = settings(&ctx.settings(), &own);
    let Some(started) = start::start(ctx, ui, &settings, &How::new(run))? else {
        return Ok(());
    };
    let Some(dir) = started.bench else {
        return Ok(());
    };
    ui.step(text!("tune.bench.runs"), None);
    watch(ui, &mut Engine::benchmark(started.child), &dir)?;
    let mut lines = vec![text!("tune.bench.title")];
    lines.extend(result(&ctx.install.logs(), &dir));
    ui.say(Kind::Info, lines);
    Ok(())
}

/// Until the drive wrote that it is done, then ends the game. It would stand there for ever.
pub fn watch(ui: &dyn Ui, game: &mut dyn Game, dir: &Path) -> Done {
    let done = dir.join("done.txt");
    while !done.exists() && game.elapsed() < LONGEST {
        wait(ui, game, PAUSE)?;
        if game.elapsed() > STARTING && game.ended() {
            break;
        }
    }
    wait(ui, game, PAUSE)?;
    game.kill();
    ui.check()
}

/// Scores the lap and writes `result.txt` beside its log.
pub fn result(logs: &Path, dir: &Path) -> Vec<Text> {
    let mut lines = score::score(logs, dir);
    let english: Vec<_> = lines.iter().map(|line| line.english() + "\r\n").collect();
    let text = format!("\u{feff}{}", english.concat());
    if let Err(error) = files::write_whole(&dir.join("result.txt"), text.as_bytes()) {
        lines.push(text!("app.fileError", &error));
    }
    lines
}
