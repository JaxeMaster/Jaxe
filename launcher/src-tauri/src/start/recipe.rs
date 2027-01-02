//! The settings of the last Play, for *Resume Previous Launch*: `Save-PlayRecipe` and `Restore-PlayRecipe`. Never
//! replays a path, a choice of files or an Advanced variable.

use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::launch::Run;
use crate::schema::schema;
use crate::settings::Settings;
use crate::ui::{Done, Stop};
use crate::{ini, saves, text, title};

use super::engine::select_engine;
use super::identity::{digest, game_file, is_hash, is_offered};

const LARGEST: u64 = 65_536;

fn path(ctx: &Ctx) -> PathBuf {
    ctx.install.logs().join("launcher").join("last-play.json")
}

/// `Get-RecipeId`.
fn identity(
    ctx: &Ctx,
    settings: &Settings,
    hardware: &Hardware,
    engine_hash: &str,
) -> Option<String> {
    let (dir, title) = title::current(&ctx.install, settings)?;
    let [game, length, ticks] = game_file(&dir.join(&title.exe)).ok()?;
    if !is_hash(engine_hash) {
        return None;
    }
    let data = saves::data_root(ctx);
    let cache = ctx.install.cache(settings);
    let data = data.to_string_lossy();
    let cache = cache.to_string_lossy();
    let mut inputs: Vec<&str> = vec![
        "launch-v1",
        &title.id,
        &game,
        &length,
        &ticks,
        &data,
        &cache,
        &hardware.gpu,
        engine_hash,
        settings.get("Extra"),
        settings.get("Mods"),
        settings.get("Multiplayer"),
        settings.get("ModMenu"),
        settings.get("Kerosene"),
        settings.get("Engine"),
        // `jaxe.ps1` wants the add-ons here, but PowerShell only writes this for a list in a list. Its files say the same.
        "System.Object[]",
    ];
    if super::driver::enabled(settings) {
        inputs.push("RADV");
    }
    Some(digest(inputs))
}

/// `Get-RecipeKeys`: the settings that are kept, when they have one of their choices.
fn keys(settings: &Settings) -> impl Iterator<Item = &'static str> {
    static KEPT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:D_\w+|Console|Resolution|Upscaler|UpscaleQuality|Taa|FrameRate|FrameGen|AntiLag|Profile|",
            r"ProfileRules|Window|CameraFov|DrawDistance|CrowdDensity|Anisotropy|Hdr|HdrPaperWhite|VSync|Ultrawide|",
            r"FsrVersion|RayTracing|StreamBudget|Compile|CompileThreads|MemoryManagement|ShaderOptimizer|WaveWidth|",
            r"Intro|FsrFgPacing|Vignette|DepthOfField|SpeckleFilter|HeatHaze|LensEffects|WeatherFix|RainFix|Ultimate|",
            r"TrafficDensity|BackgroundFps|PauseFps|LoadingFps|Controls|CrashFix|DirectObjects|FirstPerson|Fw\w+|",
            r"MeshGuard|Overlay|OverlayCorner|Prompts|SmoothOnce|UploadMode)$",
        ))
        .expect("a valid pattern")
    });
    let all = schema().defaults.iter().map(|(key, _)| key.as_str());
    all.filter(|key| KEPT.is_match(key) && is_offered(settings, key, settings.get(key)))
}

/// `Save-PlayRecipe`.
pub fn save(ctx: &Ctx, settings: &Settings, hardware: &Hardware, engine_hash: &str) -> Done {
    let Some(identity) = identity(ctx, settings, hardware, engine_hash) else {
        return Ok(());
    };
    let values: Map<String, Value> = keys(settings)
        .map(|key| (key.to_owned(), settings.get(key).into()))
        .collect();
    if !values.is_empty() {
        let record = json!({ "Version": 1, "Identity": identity, "Values": values });
        files::write_whole(&path(ctx), record.to_string().as_bytes())?;
    }
    Ok(())
}

/// `Restore-PlayRecipe`: the settings now, with those of the last Play in them.
pub fn restore(ctx: &Ctx, settings: &Settings, hardware: &Hardware) -> Done<Settings> {
    let none = || Stop::from(text!("start.noPrevious"));
    let path = path(ctx);
    if !fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= LARGEST) {
        return Err(none());
    }
    let text = ini::decode_text(&fs::read(&path)?);
    let record: Value = serde_json::from_str(&text).map_err(|_| none())?;
    let hash = files::sha256(&ctx.install.engine())?;
    let same = identity(ctx, settings, hardware, &hash)
        .is_some_and(|identity| record["Identity"].as_str() == Some(&identity));
    let there = saves::data_root(ctx).is_dir() && ctx.install.cache(settings).is_dir();
    if record["Version"] != 1 || !same || !there {
        return Err(text!("start.previousChanged").into());
    }
    let mut copy = settings.clone();
    let allowed: Vec<_> = keys(settings).collect();
    let values = record["Values"].as_object();
    for (key, value) in values.into_iter().flatten() {
        let key = allowed.iter().find(|k| k.eq_ignore_ascii_case(key));
        let value = value.as_str();
        match (key, value) {
            (Some(key), Some(value)) if is_offered(settings, key, value) => copy.set(key, value),
            _ => return Err(text!("start.previousUnsupported").into()),
        }
    }
    let newest = select_engine(&ctx.install, hardware, &copy, Run::Play) == ctx.install.engine();
    if values.is_none_or(Map::is_empty) || !newest {
        return Err(text!("start.previousEngine").into());
    }
    Ok(copy)
}
