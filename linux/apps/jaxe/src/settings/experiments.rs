use jaxe_core::config::Entry;
use jaxe_gpu::settings::{DiscardPoison, DiscardZero, KeptMb};
use serde::{Deserialize, Serialize};

use super::{Family, RecordingThreads, Settings};
use crate::run::driver::{AMD, Driver, Gpu};

jaxe_core::section! {
    pub struct Experiments / ExperimentsLayer for diagnostics {
        #[help = "Groups compatible shadows on NVIDIA (On only) or discrete RDNA 2–4 cards (patched RADV), plus opaque materials on RX 7000."]
        pub shadow_batch: Switch = Switch::Auto,
        #[help = "Uses more CPU threads to prepare each frame on the retail build."]
        pub recording_threads: RecordingThreads = RecordingThreads(5),
        #[title = "Async compute"]
        #[help = "With 6 to 8 recording threads, turn this off to run compute and graphics work in sequence."]
        pub recording_async_compute: bool = true,
        #[help = "Starts lighting earlier with the retail build's five recording threads."]
        pub lighting_first: Switch = Switch::Off,
        #[title = "Linear readback"]
        #[help = "Speeds up CPU reads but can lower frame rates after graphics changes."]
        pub linear_readback: Switch = Switch::Off,
        #[help = "Backs the game's second GPU pool only where it is used, saving about 600 MiB. Auto: on with 17 GiB of video memory or less."]
        pub slot2_demand: Switch = Switch::Auto,
        #[help = "Caches up to this many MiB of released textures in VRAM to avoid reloading them. 0 disables the cache."]
        pub kept_mb: KeptMb = KeptMb::default(),
        #[title = "Scene data in video memory"]
        #[help = "Keeps the buffers that nearly every draw reads in video memory instead of system memory, on the retail build."]
        pub scene_buffers: bool = true,
        #[title = "VRAM for streamed data"]
        #[help = "Uses spare video memory for streamed data even when little system memory is available to the GPU."]
        pub pager_card: Switch = Switch::Auto,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    #[default]
    Auto,
    On,
    Off,
}

jaxe_core::choices!(Switch {
    Switch::Auto => "Auto",
    Switch::On => "On",
    Switch::Off => "Off",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub on: Option<bool>,
    pub why: String,
}

impl Decision {
    fn on(why: impl Into<String>) -> Self {
        Self { on: Some(true), why: why.into() }
    }

    fn off(why: impl Into<String>) -> Self {
        Self { on: Some(false), why: why.into() }
    }

    fn later(why: impl Into<String>) -> Self {
        Self { on: None, why: why.into() }
    }

    pub fn is_on(&self) -> bool {
        self.on == Some(true)
    }

    pub fn shown(&self) -> &'static str {
        match self.on {
            Some(true) => "on",
            Some(false) => "off",
            None => "auto",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    pub shadow_batch: Decision,
    pub lighting_first: Decision,
    pub linear_readback: Decision,
    pub slot2_demand: Decision,
    pub pager_card: Decision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discard_zero: Option<DiscardZero>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub recording_stock_fallback: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

pub struct Launch<'a> {
    pub settings: &'a Settings,
    pub driver: &'a Driver,
    pub gpus: &'a [Gpu],
    pub recording_defaulted: bool,
    pub retail_build: bool,
}

impl Decided {
    pub fn at_launch(launch: &Launch<'_>) -> Self {
        Self::with(&launch.settings.experiments, Some(launch))
    }

    pub fn outside_a_run(asked: &Experiments) -> Self {
        Self::with(asked, None)
    }

    fn with(asked: &Experiments, launch: Option<&Launch<'_>>) -> Self {
        let decide = |switch: Switch, rule: fn(&Launch<'_>) -> Decision| match (switch, launch) {
            (Switch::On, _) => Decision::on("asked"),
            (Switch::Off, _) => Decision::off("asked"),
            (Switch::Auto, Some(launch)) => rule(launch),
            (Switch::Auto, None) => Decision::off("auto, outside a run"),
        };
        Self {
            shadow_batch: decide(asked.shadow_batch, shadow_batch),
            lighting_first: decide(asked.lighting_first, |_| Decision::off("opt-in only")),
            linear_readback: decide(asked.linear_readback, |_| Decision::off("opt-in only")),
            slot2_demand: decide(asked.slot2_demand, |_| Decision::later("decided as the game starts, from the card's video memory")),
            pager_card: decide(asked.pager_card, |_| Decision::on("uses spare VRAM on demand with at least 512 MiB of GTT free")),
            discard_zero: launch.and_then(effective_discard_zero),
            recording_stock_fallback: launch.is_some_and(|launch| {
                launch.recording_defaulted
                    && !launch.retail_build
                    && (asked.recording_threads.0 != 5 || !asked.recording_async_compute)
            }),
        }
    }

    pub fn each(&self) -> Vec<(String, Decision)> {
        let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(self) else {
            return Vec::new();
        };
        fields
            .into_iter()
            .filter_map(|(name, decision)| Some((format!("experiments.{name}"), serde_json::from_value(decision).ok()?)))
            .collect()
    }

    pub fn of(&self, key: &str) -> Option<Decision> {
        self.each().into_iter().find(|(name, _)| name == key).map(|(_, decision)| decision)
    }

    pub fn ran(&self, mut entries: Vec<Entry>) -> Vec<Entry> {
        let each = self.each();
        for entry in &mut entries {
            if let Some((_, decision)) = each.iter().find(|(key, decision)| *key == entry.key && decision.on.is_some()) {
                entry.value = Some(decision.shown().into());
            } else if entry.key == "dev.discard_zero"
                && let Some(mode) = self.discard_zero
            {
                entry.value = Some(jaxe_core::config::name(&mode).into());
            } else if self.recording_stock_fallback {
                match entry.key.as_str() {
                    "experiments.recording_threads" => entry.value = Some(5i64.into()),
                    "experiments.recording_async_compute" => entry.value = Some(true.into()),
                    _ => {}
                }
            }
        }
        entries
    }
}

fn shadow_batch(launch: &Launch<'_>) -> Decision {
    if launch.driver.family == Family::Nvidia {
        Decision::off("NVIDIA shadow batching is opt-in until tested on more cards")
    } else if launch.settings.driver.overrides_icd() {
        Decision::off("driver.env names another Vulkan driver")
    } else if !batches_shadows(launch.gpus) {
        Decision::off("no compatible Radeon card")
    } else {
        Decision::on("a compatible Radeon card on patched RADV")
    }
}

fn batches_shadows(gpus: &[Gpu]) -> bool {
    use jaxe_gpu::vk::host::MenuFacts;
    gpus.iter().any(|gpu| {
        crate::run::driver::discrete_rdna2(gpu)
            || gpu.device_id().is_some_and(|id| MenuFacts::discrete_rdna3(gpu.vendor, id))
            || crate::run::driver::rdna4(gpu)
    })
}

fn effective_discard_zero(launch: &Launch<'_>) -> Option<DiscardZero> {
    if launch.driver.family != Family::Radv
        || launch.settings.dev.discard_zero != DiscardZero::Need
        || launch.settings.dev.discard_poison != DiscardPoison::None
    {
        return None;
    }
    let primary_amd = launch
        .gpus
        .iter()
        .filter(|gpu| gpu.vendor == AMD)
        .filter(|gpu| launch.settings.driver.gpu.is_none_or(|card| {
            gpu.vendor == card.vendor && gpu.device_id() == Some(card.device)
        }))
        .max_by_key(|gpu| (gpu.memory, gpu.boot));
    primary_amd
        .is_some_and(crate::run::driver::rdna3)
        .then_some(DiscardZero::Fill)
}

pub fn slot2_demand(decided: &Decision, local_mib: Option<u64>, integrated: bool, retail_hooks: bool) -> (bool, &str) {
    match decided.on {
        Some(on) => (on, decided.why.as_str()),
        None if !retail_hooks => (false, "auto: the build lacks slot 2 hooks"),
        None if integrated => (true, "auto: integrated GPU shares system memory"),
        None if local_mib.is_none_or(|mib| mib <= 17 * 1024) => (true, "auto: local VRAM size <= 17 GiB"),
        None => (false, "auto: local VRAM size > 17 GiB"),
    }
}

impl Experiments {
    pub fn conflict(&self) -> Option<&'static str> {
        match self.recording_threads.0 {
            5 if !self.recording_async_compute => Some("Disabling async compute requires 6 to 8 recording threads."),
            6..=8 if self.lighting_first == Switch::On => Some("Lighting first requires 5 recording threads."),
            _ => None,
        }
    }
}

pub fn plain() -> Vec<(String, toml::Value)> {
    let mut entries = Vec::new();
    jaxe_core::config::Section::entries(&Experiments::default(), "experiments", &jaxe_core::config::Origins::default(), &mut entries);
    entries
        .into_iter()
        .filter_map(|entry| {
            let value = entry.value?;
            let off = value.clone().try_into::<Switch>().is_ok_and(|switch| switch == Switch::Auto);
            Some((entry.key, if off { "off".into() } else { value }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn card(vendor: u32, device: &str) -> Gpu {
        Gpu {
            sysfs: PathBuf::new(),
            vendor,
            device: device.to_owned(),
            revision: String::new(),
            boot: false,
            memory: 0,
        }
    }

    #[test]
    fn shadow_batching_starts_on_for_supported_radeons_and_requires_opt_in_on_nvidia() {
        let mut settings = Settings::default();
        let radv = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let nvidia = Driver { family: Family::Nvidia, icd: None, reason: String::new() };
        let rx_9070_xt = || card(AMD, "0x7550");
        let radeon_610m = || card(AMD, "0x13c0");
        let rx_7900_xtx = || card(AMD, "0x744c");
        let rtx_4090 = || card(0x10de, "0x2684");
        let cases = [
            ("RDNA 4 alone", &radv, vec![rx_9070_xt()], true),
            ("RDNA 4 beside a Ryzen's integrated graphics", &radv, vec![radeon_610m(), rx_9070_xt()], true),
            ("integrated graphics alone", &radv, vec![radeon_610m()], false),
            ("RDNA 3 alone", &radv, vec![rx_7900_xtx()], true),
            ("no GPU found", &radv, vec![], false),
            ("NVIDIA beside RDNA 4", &nvidia, vec![rtx_4090(), rx_9070_xt()], false),
        ];
        for (case, driver, gpus, want) in cases {
            let decided = Decided::at_launch(&Launch {
                settings: &settings,
                driver,
                gpus: &gpus,
                recording_defaulted: true,
                retail_build: true,
            });
            assert_eq!(decided.shadow_batch.on, Some(want), "{case}");
        }

        settings.experiments.shadow_batch = Switch::On;
        let decided = Decided::at_launch(&Launch {
            settings: &settings,
            driver: &nvidia,
            gpus: &[rtx_4090()],
            recording_defaulted: true,
            retail_build: true,
        });
        assert!(decided.shadow_batch.is_on());
    }

    #[test]
    fn slot2_demand_respects_budget_hooks_and_what_was_asked() {
        let asked = |on| Decision { on: Some(on), why: "asked".into() };
        let auto = Decision::later("");
        assert!(slot2_demand(&asked(true), Some(24 * 1024), false, false).0);
        assert!(!slot2_demand(&asked(false), Some(8 * 1024), false, true).0);
        assert!(!slot2_demand(&auto, Some(12 * 1024), false, false).0);
        assert!(slot2_demand(&auto, Some(12 * 1024), false, true).0);
        assert!(slot2_demand(&auto, Some(8188), false, true).0);
        assert!(slot2_demand(&auto, Some(16 * 1024 + 512), false, true).0);
        assert!(slot2_demand(&auto, Some(17 * 1024), false, true).0);
        assert!(!slot2_demand(&auto, Some(17 * 1024 + 1), false, true).0);
        assert!(!slot2_demand(&auto, Some(24 * 1024), false, true).0);
        assert!(slot2_demand(&auto, Some(24 * 1024), true, true).0);
        assert!(slot2_demand(&auto, None, false, true).0);
    }

    #[test]
    fn effective_discard_zero_detects_rdna3_fallback_and_rewrites_ran_entries() {
        let gpu = |vendor, device: &str, memory_gib: u64, boot: bool| Gpu {
            sysfs: PathBuf::new(),
            vendor,
            device: device.to_owned(),
            revision: String::new(),
            boot,
            memory: memory_gib * 1024 * 1024 * 1024,
        };
        let radv = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let nvidia = Driver { family: Family::Nvidia, icd: None, reason: String::new() };
        let rx_7900_xt = || gpu(AMD, "0x744c", 20, true);
        let rdna2_igpu = || gpu(AMD, "0x164e", 1, false);
        let rdna3_igpu = || gpu(AMD, "0x15bf", 1, false);
        let rx_9070_xt = || gpu(AMD, "0x7550", 16, true);
        let rtx_4090 = || gpu(0x10de, "0x2684", 24, true);

        let base = Settings::default();
        let cases = [
            ("RDNA 3 alone on RADV", &radv, vec![rx_7900_xt()], DiscardZero::Need, DiscardPoison::None, Some(DiscardZero::Fill)),
            ("RDNA 3 dGPU + RDNA 2 iGPU", &radv, vec![rdna2_igpu(), rx_7900_xt()], DiscardZero::Need, DiscardPoison::None, Some(DiscardZero::Fill)),
            ("RDNA 4 dGPU + RDNA 3 iGPU", &radv, vec![rdna3_igpu(), rx_9070_xt()], DiscardZero::Need, DiscardPoison::None, None),
            ("NVIDIA dGPU + RDNA 3 iGPU", &nvidia, vec![rdna3_igpu(), rtx_4090()], DiscardZero::Need, DiscardPoison::None, None),
            ("explicit fill", &radv, vec![rx_7900_xt()], DiscardZero::Fill, DiscardPoison::None, None),
            ("explicit each", &radv, vec![rx_7900_xt()], DiscardZero::Each, DiscardPoison::None, None),
            ("need with poison", &radv, vec![rx_7900_xt()], DiscardZero::Need, DiscardPoison::Skipped, None),
        ];

        for (case, driver, gpus, zero, poison, want) in cases {
            let mut settings = base.clone();
            settings.dev.discard_zero = zero;
            settings.dev.discard_poison = poison;
            let decided = Decided::at_launch(&Launch {
                settings: &settings,
                driver,
                gpus: &gpus,
                recording_defaulted: true,
                retail_build: true,
            });
            assert_eq!(decided.discard_zero, want, "{case}");

            let mut entries = Vec::new();
            jaxe_core::config::Section::entries(&settings, "", &jaxe_core::config::Origins::default(), &mut entries);
            let ran = decided.ran(entries);
            let reported = ran.into_iter().find(|e| e.key == "dev.discard_zero").and_then(|e| e.value);
            let expected = jaxe_core::config::name(&want.unwrap_or(zero));
            assert_eq!(reported, Some(expected.into()), "{case}: ran value");
        }
    }

    #[test]
    fn unknown_build_recording_fallback_applies_only_to_automatic_rdna2_default_and_rewrites_ran_entries() {
        let radv = Driver { family: Family::Radv, icd: None, reason: String::new() };
        let rx_6750_xt = [card(AMD, "0x73df")];
        let cases = [
            ("RDNA 2 automatic default on retail build", 8, false, Switch::Off, true, true, false, 8i64, false, "off"),
            ("RDNA 2 automatic default on unknown build", 8, false, Switch::Off, true, false, true, 5, true, "off"),
            ("explicit 6 threads on unknown build", 6, false, Switch::Off, false, false, false, 6, false, "off"),
            ("explicit async off on unknown build", 8, false, Switch::Off, false, false, false, 8, false, "off"),
            ("explicit lighting_first on unknown build", 5, true, Switch::On, true, false, false, 5, true, "on"),
        ];

        for (case, threads, keep_async, lighting_first, recording_defaulted, retail_build, want_fallback, want_threads, want_async, want_lighting) in cases {
            let mut settings = Settings::default();
            settings.experiments.recording_threads = RecordingThreads(threads);
            settings.experiments.recording_async_compute = keep_async;
            settings.experiments.lighting_first = lighting_first;

            let decided = Decided::at_launch(&Launch {
                settings: &settings,
                driver: &radv,
                gpus: &rx_6750_xt,
                recording_defaulted,
                retail_build,
            });
            assert_eq!(decided.recording_stock_fallback, want_fallback, "{case}: fallback");

            let mut entries = Vec::new();
            jaxe_core::config::Section::entries(&settings, "", &jaxe_core::config::Origins::default(), &mut entries);
            let ran = decided.ran(entries);
            let value = |key: &str| ran.iter().find(|e| e.key == key).and_then(|e| e.value.clone());
            assert_eq!(value("experiments.recording_threads"), Some(want_threads.into()), "{case}: reported threads");
            assert_eq!(value("experiments.recording_async_compute"), Some(want_async.into()), "{case}: reported async");
            assert_eq!(value("experiments.lighting_first"), Some(want_lighting.into()), "{case}: reported lighting_first");
        }
    }
}
