//! The last settings that worked, offered once after a start that failed: `Get-PlayRecovery`. Only for ordinary Play
//! with the same engine, game, GPU and save profile.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::settings::Settings;
use crate::ui::{Done, Ui};
use crate::{ini, saves, text, title};

use super::identity::{digest, game_file, is_hash, is_offered};
use super::linked::same;

const PICKS: [&str; 23] = [
    "Resolution",
    "Upscaler",
    "UpscaleQuality",
    "Taa",
    "FrameRate",
    "FrameGen",
    "AntiLag",
    "Window",
    "Hdr",
    "Ultrawide",
    "FsrVersion",
    "RayTracing",
    "VSync",
    "StreamBudget",
    "Compile",
    "MemoryManagement",
    "D_texture_detail",
    "D_texture_streaming_quality",
    "D_lod_scale",
    "D_reflection_quality",
    "D_full_size_glass",
    "D_full_size_water",
    "D_global_illumination_quality",
];
/// The file has a few short lines. A larger one is not ours.
const LARGEST: u64 = 16_384;

type Picks = Map<String, Value>;

/// What is known about these settings on this PC.
#[derive(Debug)]
pub struct Recovery {
    path: PathBuf,
    picks: Picks,
    good: Option<Picks>,
    /// The settings to start with instead, once the player agreed.
    pub retry: Option<Settings>,
}

/// `Get-PlayRecovery`. Asks when the last start with these settings failed and others worked before.
pub fn look(
    ctx: &Ctx,
    ui: &dyn Ui,
    settings: &Settings,
    hardware: &Hardware,
    engine: &Path,
    engine_hash: &str,
) -> Option<Recovery> {
    static OVERRIDES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)JAXE_(DATA_DIR|RECOVERY_SESSION)\s*=").expect("a valid pattern")
    });
    let (dir, title) = title::current(&ctx.install, settings)?;
    if title.id.is_empty()
        || !is_hash(engine_hash)
        || OVERRIDES.is_match(settings.get("Extra"))
        || settings.on("Multiplayer")
    {
        return None;
    }
    let [game, length, ticks] = game_file(&dir.join(&title.exe)).ok()?;
    let key = digest([
        "v1",
        &engine.to_string_lossy(),
        engine_hash,
        &game,
        &length,
        &ticks,
        &saves::data_root(ctx).to_string_lossy(),
        &title.id,
        &saves::account(ctx),
        &hardware.gpu,
        settings.get("Extra"),
    ]);
    let picks: Picks = PICKS
        .iter()
        .map(|key| (*key, settings.get(key)))
        .filter(|(key, value)| is_offered(settings, key, value))
        .map(|(key, value)| (key.to_owned(), value.into()))
        .collect();
    if picks.is_empty() {
        return None;
    }
    let mut found = Recovery {
        path: ctx.install.logs().join(format!("launcher/play-{key}.json")),
        picks,
        good: None,
        retry: None,
    };
    if let Some(good) = found.offer(settings)
        && ui.confirm(vec![text!("msg.playRecovery")])
    {
        let mut copy = settings.clone();
        for (key, value) in &good {
            copy.set(key, value.as_str().unwrap_or_default());
        }
        found.retry = Some(copy);
    }
    Some(found)
}

impl Recovery {
    /// Reads the file, and returns the settings to offer.
    fn offer(&mut self, settings: &Settings) -> Option<Picks> {
        if fs::metadata(&self.path).ok()?.len() > LARGEST {
            return None;
        }
        let text = ini::decode_text(&fs::read(&self.path).ok()?);
        let prior: Value = serde_json::from_str(&text).ok()?;
        let mut good = Picks::new();
        for key in self.picks.keys() {
            let value = prior["Good"][key.as_str()].as_str()?;
            if !is_offered(settings, key, value) {
                return None;
            }
            good.insert(key.clone(), value.into());
        }
        let other = |from: &Value| {
            let same =
                |(key, pick): (&String, &Value)| same(pick.as_str(), from[key.as_str()].as_str());
            !self.picks.iter().all(same)
        };
        let failed = &prior["Failed"];
        let changed = other(&prior["Good"]);
        let same_failure = !other(failed);
        self.good = Some(good.clone());
        if !failed.is_object() {
            return None;
        }
        // Used up before it is offered: a second failure cannot loop.
        self.save(None).ok()?;
        (changed && same_failure).then_some(good)
    }

    /// `Save-PlayRecovery`.
    fn save(&self, failed: Option<&Picks>) -> Done {
        let record = json!({ "Good": self.good, "Failed": failed });
        files::write_whole(&self.path, record.to_string().as_bytes())?;
        Ok(())
    }

    /// `Complete-PlayRecovery`: what a run's log says about its settings.
    pub fn complete(mut self, log: &str, code: Option<i32>) {
        let Some(code) = code.filter(|_| self.retry.is_none()) else {
            return;
        };
        // As Tune: the first picture or one frame of loading is not enough. Each time in the log counts once.
        let times = drawn(log);
        if times >= 3 {
            self.good = Some(self.picks.clone());
            let _ = self.save(None);
        } else if self.good.is_some()
            && code != 0
            && times == 0
            && log.contains("jaxe_gpu::session: boot stage=")
        {
            let _ = self.save(Some(&self.picks));
        }
    }
}

/// How many different times the log has with a full picture drawn, up to 3.
fn drawn(log: &str) -> usize {
    static FRAMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^([0-9T:.-]+Z) +INFO jaxe_gpu::host: [0-9.]+ fps, ([^\r\n]+?), ([0-9]{1,10}) draws/frame",
        )
        .expect("a valid pattern")
    });
    let mut times = BTreeSet::new();
    for frame in FRAMES.captures_iter(log) {
        let draws = frame[3].parse().unwrap_or(0_u64);
        if frame[2].chars().count() <= 768 && draws >= 1500 {
            times.insert(frame.get(1).map(|m| m.as_str().to_owned()));
        }
        if times.len() >= 3 {
            break;
        }
    }
    times.len()
}
