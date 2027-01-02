//! The last settings that worked, offered once after a start that failed: `Get-PlayRecovery`. Only for ordinary Play
//! with the same engine, game, GPU and save profile.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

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
use super::{clean_retry, gpu_retry, proxy_retry};

const PICKS: [&str; 24] = [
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
    "D_screen_lighting",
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
    root: PathBuf,
    pub(super) clean_play: bool,
    vise_on: bool,
    radv: bool,
    gpu_retry: bool,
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
        root: ctx.install.root.clone(),
        clean_play: false,
        vise_on: settings.on("ModMenu"),
        radv: super::driver::enabled(settings),
        gpu_retry: gpu_retry::enabled(settings.get("Extra")),
        retry: None,
    };
    if let Some((copy, offer)) = found.offer(settings) {
        let prompt = match &offer {
            Offer::Dx12 => text!("msg.radvOverlayRetry"),
            Offer::Profile => text!("msg.playRecovery"),
            Offer::Gpu => text!("msg.gpuRetry"),
            Offer::Plugin(name) if *name == super::plugin_retry::VOICE => text!("msg.voiceRetry"),
            Offer::Plugin(name) => text!("msg.viseRetry", *name),
            Offer::Clean => text!("msg.breakRetry"),
            Offer::Managed(_) => text!("msg.winmmRetry"),
        };
        if ui.confirm(vec![prompt]) {
            found.clean_play = matches!(&offer, Offer::Clean | Offer::Plugin(_));
            if let Offer::Managed(expected) = offer
                && !proxy_retry::stamp(&found.root, files::sha256)
                    .is_some_and(|now| now.eq_ignore_ascii_case(&expected))
            {
                return Some(found);
            }
            found.retry = Some(copy);
        }
    }
    Some(found)
}

enum Offer {
    Dx12,
    Profile,
    Gpu,
    Plugin(&'static str),
    Clean,
    Managed(String),
}

impl Recovery {
    /// Reads the file, and returns the settings to offer.
    fn offer(&mut self, settings: &Settings) -> Option<(Settings, Offer)> {
        if fs::metadata(&self.path).ok()?.len() > LARGEST {
            return None;
        }
        let text = ini::decode_text(&fs::read(&self.path).ok()?);
        let prior: Value = serde_json::from_str(&text).ok()?;
        self.good = self
            .picks
            .keys()
            .map(|key| {
                let value = prior["Good"][key.as_str()].as_str()?;
                is_offered(settings, key, value).then(|| (key.clone(), Value::from(value)))
            })
            .collect::<Option<Picks>>();
        let matches = |from: &Value| {
            self.picks
                .iter()
                .all(|(key, pick)| same(pick.as_str(), from[key.as_str()].as_str()))
        };
        let failed = &prior["Failed"];
        let mut copy = settings.clone();
        if !prior["HangUtc"].is_null() {
            // Consume first, even on a decline, expired offer or changed picks.
            self.save(None, None).ok()?;
            if !self.gpu_retry
                || !gpu_retry::fresh(now()?, prior["HangUtc"].as_u64()?)
                || !matches(failed)
            {
                return None;
            }
            if !prior["RadvOverlay"].is_null() {
                if !self.radv || prior["RadvOverlay"].as_bool() != Some(true) {
                    return None;
                }
                copy.set("GraphicsDriver", "DX12 (Default)");
                return Some((copy, Offer::Dx12));
            }
            if !prior["VisePlugin"].is_null() {
                let name = super::radio_retry::known(prior["VisePlugin"].as_str()?)?;
                let keys = super::plugin_retry::disable(
                    name,
                    self.vise_on,
                    settings.is("Mods", "Off"),
                    settings.get("Extra"),
                )?;
                for &key in keys {
                    copy.set(key, "Off");
                }
                return Some((copy, Offer::Plugin(name)));
            }
            if prior["CleanPlay"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("breakpoint"))
            {
                if clean_retry::manual(settings.get("Extra"))
                    || (settings.is("Mods", "Off")
                        && !settings.on("ModMenu")
                        && settings.is("FrameGen", "Off")
                        && !settings.is("FrameRate", "30 game, 60 shown")
                        && (settings.get("AmdNrFgMode").is_empty()
                            || settings.is("AmdNrFgMode", "Off")))
                {
                    return None;
                }
                for key in ["Mods", "ModMenu", "Kerosene", "FrameGen", "AmdNrFgMode"] {
                    copy.set(key, "Off");
                }
                if copy.is("FrameRate", "30 game, 60 shown") {
                    copy.set("FrameRate", "30");
                }
                return Some((copy, Offer::Clean));
            }
            if !prior["Winmm"].is_null() {
                let stamp = prior["Winmm"].as_str()?;
                if stamp.is_empty()
                    || proxy_retry::overridden(settings.get("Extra"))
                    || !proxy_retry::stamp(&self.root, files::sha256)?.eq_ignore_ascii_case(stamp)
                {
                    return None;
                }
                for (key, value) in [
                    ("Upscaler", "FSR"),
                    ("Taa", "Default"),
                    ("FsrVersion", "Auto"),
                    ("FrameGen", "Off"),
                    ("AmdNrEnabled", "Off"),
                    ("AmdNrFgMode", "Off"),
                    ("AmdNrQuickNr", "Off"),
                ] {
                    copy.set(key, value);
                }
                if copy.is("FrameRate", "30 game, 60 shown") {
                    copy.set("FrameRate", "30");
                }
                return Some((copy, Offer::Managed(stamp.to_owned())));
            }
            if !is_offered(settings, "FrameRate", "30") || !is_offered(settings, "FrameGen", "Off")
            {
                return None;
            }
            let extra = gpu_retry::retry_extra(
                settings.get("Extra"),
                settings.get("FrameRate"),
                settings.get("FrameGen"),
                settings.get("AmdNrFgMode"),
            )?;
            copy.set("FrameRate", "30");
            copy.set("FrameGen", "Off");
            copy.set("AmdNrFgMode", "Off");
            copy.set("Extra", &extra);
            return Some((copy, Offer::Gpu));
        }
        let good = self.good.as_ref()?;
        if !failed.is_object() {
            return None;
        }
        self.save(None, None).ok()?;
        if matches(&prior["Good"]) || !matches(failed) {
            return None;
        }
        for (key, value) in good {
            copy.set(key, value.as_str()?);
        }
        Some((copy, Offer::Profile))
    }

    fn save(&self, failed: Option<&Picks>, hang_utc: Option<u64>) -> Done {
        self.save_with_reason(failed, hang_utc, None)
    }

    fn save_with_reason(
        &self,
        failed: Option<&Picks>,
        hang_utc: Option<u64>,
        reason: Option<Offer>,
    ) -> Done {
        let mut record = json!({ "Good": self.good, "Failed": failed });
        if let Some(when) = hang_utc {
            record["HangUtc"] = when.into();
        }
        match reason {
            Some(Offer::Managed(stamp)) => record["Winmm"] = stamp.into(),
            Some(Offer::Clean) => record["CleanPlay"] = "breakpoint".into(),
            Some(Offer::Dx12) => record["RadvOverlay"] = true.into(),
            Some(Offer::Plugin(name)) => record["VisePlugin"] = name.into(),
            _ => {}
        }
        files::write_whole(&self.path, record.to_string().as_bytes())?;
        Ok(())
    }

    /// `Complete-PlayRecovery`: what a run's log says about its settings.
    pub fn complete(mut self, log: &str, code: Option<i32>) {
        use gpu_retry::ResultOfPlay::*;
        let result = gpu_retry::classify(log, code, self.retry.is_some(), self.gpu_retry, drawn);
        if self.radv
            && self.gpu_retry
            && self.retry.is_none()
            && code.is_some_and(|c| c != 0)
            && !matches!(result, GpuHang | PreviousProfile)
            && super::radio_retry::overlay(log)
        {
            if let Some(when) = now() {
                let _ = self.save_with_reason(Some(&self.picks), Some(when), Some(Offer::Dx12));
            }
            return;
        }
        match result {
            ViseCrash(name) => {
                if super::plugin_retry::record(name, self.vise_on)
                    && let Some(when) = now()
                {
                    let _ = self.save_with_reason(
                        Some(&self.picks),
                        Some(when),
                        Some(Offer::Plugin(name)),
                    );
                }
            }
            CleanPlay => {
                if let Some(when) = now() {
                    let _ =
                        self.save_with_reason(Some(&self.picks), Some(when), Some(Offer::Clean));
                }
            }
            ProxyCrash => {
                if let Some(when) = now()
                    && let Some(stamp) = proxy_retry::stamp(&self.root, files::sha256)
                {
                    let _ = self.save_with_reason(
                        Some(&self.picks),
                        Some(when),
                        Some(Offer::Managed(stamp)),
                    );
                }
            }
            GpuHang => {
                if let Some(when) = now() {
                    let _ = self.save(Some(&self.picks), Some(when));
                }
            }
            Working => {
                self.good = Some(self.picks.clone());
                let _ = self.save(None, None);
            }
            PreviousProfile if self.good.is_some() => {
                let _ = self.save(Some(&self.picks), None);
            }
            _ => {}
        }
    }
}

fn now() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// How many different times the log has with a full picture drawn, up to 3.
fn drawn(log: &str) -> usize {
    static FRAMES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^([0-9T:.-]+Z) +INFO jaxe_gpu::host: [0-9.]+ fps, [^\r\n]{1,768}?, ([0-9]{1,10}) draws/frame",
        )
        .expect("a valid pattern")
    });
    let mut times = BTreeSet::new();
    for frame in FRAMES.captures_iter(log) {
        let draws = frame[2].parse().unwrap_or(0_u64);
        if draws >= 1500 {
            times.insert(frame.get(1).map(|m| m.as_str().to_owned()));
        }
        if times.len() >= 3 {
            break;
        }
    }
    times.len()
}
