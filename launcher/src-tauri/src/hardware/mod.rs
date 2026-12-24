//! What this PC has: `Get-Hardware` and the readings around it.

use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::settings::Settings;

/// `Get-GpuGeneration`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub enum Gen {
    #[serde(rename = "RDNA4")]
    Rdna4,
    #[serde(rename = "RDNA3.5")]
    Rdna35,
    #[serde(rename = "RDNA3")]
    Rdna3,
    #[serde(rename = "RDNA2")]
    Rdna2,
    #[default]
    Other,
}

/// `Win32_VideoController`, as much as the launcher uses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Adapter {
    pub name: String,
    pub pnp_id: String,
    pub driver: String,
    pub driver_date: String,
}

/// `Get-CpuLayout`: `None` in `Hardware` when Windows' answer does not fit the processor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuLayout {
    pub cores: u32,
    pub threads: u32,
    /// Cores of the fastest class, and their threads.
    pub fast: u32,
    pub fast_threads: u32,
    pub classes: u32,
    pub middle: u32,
}

/// `Get-Hardware`. Sizes that are not known are 0, texts are empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: String,
    pub generation: Gen,
    pub is_amd: bool,
    pub driver: String,
    pub adapters: Vec<Adapter>,
    pub vram_gb: u32,
    /// The capped 32-bit reading, which only the Classic rules use.
    pub classic_vram_gb: Option<u32>,
    pub ram_gb: u32,
    /// `ram.one` or `ram.mixed`, a text key.
    pub ram_notice: Option<&'static str>,
    pub threads: u32,
    pub cpu: String,
    pub cpu_vendor: String,
    pub cpu_layout: Option<CpuLayout>,
}

/// The PC's hardware, read once and corrected when the engine names the adapter it uses.
#[derive(Default)]
pub struct Machine(Mutex<Option<Arc<Hardware>>>);

impl Machine {
    /// As read. The first call reads it, which takes a moment.
    pub fn get(&self) -> Arc<Hardware> {
        let mut now = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        now.get_or_insert_with(|| Arc::new(detect())).clone()
    }

    /// Replaces it: after the engine's own reading, and in tests.
    pub fn set(&self, hardware: Hardware) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(hardware));
    }

    /// `Initialize-ProfileHardware`: what the profile rules of these settings see.
    pub fn for_rules(&self, settings: &Settings) -> Hardware {
        let mut hardware = (*self.get()).clone();
        match hardware.classic_vram_gb.filter(|gb| *gb > 0) {
            Some(gb) if settings.is("ProfileRules", "Classic") => hardware.vram_gb = gb,
            Some(_) => hardware.classic_vram_gb = None,
            None => {}
        }
        hardware
    }
}

fn detect() -> Hardware {
    Hardware::default()
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
