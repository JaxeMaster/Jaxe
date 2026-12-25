//! What this PC has: `Get-Hardware` and the readings around it, the GPU check, and the settings that follow from them.
//! `read.rs` asks Windows; the rest works on what it found and runs everywhere.

use std::sync::{Arc, PoisonError};
use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;
use crate::text;

pub mod auto;
pub mod detect;
pub mod engine;
mod machine;
pub mod pagefile;
pub mod probe;
pub mod read;
pub mod rebar;
#[cfg(windows)]
mod wmi;

pub use machine::Machine;
pub use read::{hdr, screen};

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
    /// RX 400 and RX 500.
    Polaris,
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
    /// `yyyy-MM-dd` in local time, empty when Windows does not know it.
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

/// `[Windows.Forms.Screen]::PrimaryScreen.Bounds`, in real pixels. 0 when there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}

/// The hardware the rules see, without what identifies this PC's parts.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown<'a> {
    gpu: &'a str,
    generation: Gen,
    is_amd: bool,
    driver: &'a str,
    vram_gb: u32,
    classic_vram_gb: Option<u32>,
    ram_gb: u32,
    ram_notice: Option<&'static str>,
    threads: u32,
    cpu: &'a str,
}

/// The GPU check begins: its last result is gone.
fn checking(ctx: &Ctx) {
    let _one = ctx
        .machine
        .showing
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ctx.fact("rebar", &None::<rebar::Details>);
}

/// `Update-ProfileHardware` and `Update-RebarDisplay`: tells the window.
fn show(ctx: &Ctx) {
    // The wait for Windows is before the lock, not under it.
    ctx.machine.get();
    let _one = ctx
        .machine
        .showing
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let hardware = ctx.machine.for_rules(&ctx.settings());
    ctx.fact(
        "hardware",
        &Shown {
            gpu: &hardware.gpu,
            generation: hardware.generation,
            is_amd: hardware.is_amd,
            driver: &hardware.driver,
            vram_gb: hardware.vram_gb,
            classic_vram_gb: hardware.classic_vram_gb,
            ram_gb: hardware.ram_gb,
            ram_notice: hardware.ram_notice,
            threads: hardware.threads,
            cpu: &hardware.cpu,
        },
    );
    ctx.fact("rebar", &ctx.machine.check.details(&hardware));
}

/// The ReBAR line and its readings in English, as *Copy Launch Info* has them.
pub fn rebar_report(ctx: &Ctx) -> String {
    let hardware = ctx.machine.for_rules(&ctx.settings());
    match ctx.machine.check.details(&hardware) {
        Some(details) => details.report(),
        None => text!("hardware.checking").english(),
    }
}

pub fn begin(ctx: &Arc<Ctx>) {
    auto::first_start(ctx);
    let late = ctx.clone();
    thread::spawn(move || {
        if late.machine.read() {
            // Everything was put together without the hardware.
            late.touch();
        }
    });
    probe::start(ctx);
}

pub fn refresh(ctx: &Arc<Ctx>) {
    show(ctx);
    ctx.fact("screen", &ctx.machine.screen());
    ctx.fact("engine", &engine::selected(ctx));
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Link {
    Guide,
    Drivers,
    Requirements,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "detect" => Ok(job::start(ctx, "hardware.detect", auto::detect)?.into()),
        "probe" => {
            probe::start(ctx);
            reply(())
        }
        "open" => {
            let hardware = ctx.machine.for_rules(&ctx.settings());
            let maker = ctx
                .machine
                .check
                .details(&hardware)
                .map_or_else(|| rebar::Maker::of(&hardware.gpu), |details| details.maker);
            let address = match input::<Link>(value)? {
                Link::Guide => maker.guide(),
                Link::Drivers => maker.drivers().ok_or(Refusal::Unknown)?,
                Link::Requirements => rebar::REQUIREMENTS,
            };
            crate::open::browse(address).map_err(|_| Refusal::Failed {
                lines: vec![text!("hardware.openFailed", address)],
            })?;
            reply(())
        }
        "drives" => reply(pagefile::drives()?),
        "pageFile" => {
            let drive: String = input(value)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn crate::ui::Ui| {
                pagefile::set(&drive, ui, &|| ctx.jobs.closing())
            };
            Ok(job::start(ctx, "hardware.pageFile", work)?.into())
        }
        _ => Err(Refusal::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    fn capped() -> Hardware {
        Hardware {
            gpu: "AMD Radeon RX 6700 XT".into(),
            generation: Gen::Rdna2,
            is_amd: true,
            classic_vram_gb: Some(4),
            ram_gb: 16,
            ..Hardware::default()
        }
    }

    #[test]
    fn the_window_gets_no_device_numbers() {
        let test = testing::ctx("hardware-facts");
        let mut hardware = capped();
        hardware.adapters = vec![Adapter {
            name: hardware.gpu.clone(),
            pnp_id: r"PCI\VEN_1002&DEV_73DF&SUBSYS_0001".into(),
            ..Adapter::default()
        }];
        test.machine.set(hardware);
        test.machine.set_display(
            Screen {
                width: 2560,
                height: 1440,
            },
            true,
        );
        refresh(&test.ctx);
        let facts = test.facts();
        assert_eq!(facts["hardware"]["generation"], "RDNA2");
        assert_eq!(facts["screen"]["height"], 1440);
        assert!(facts["rebar"].is_null(), "not checked yet");
        assert!(!serde_json::to_string(&facts).unwrap().contains("SUBSYS"));
        assert!(test.machine.hdr());
    }

    #[test]
    fn links_and_drives_are_named_from_fixed_lists() {
        let test = testing::ctx("hardware-links");
        test.machine.set(capped());
        for bad in ["https://example.com", "Guide", ""] {
            assert_eq!(action(&test.ctx, "open", bad.into()), Err(Refusal::Unknown));
        }
        assert_eq!(
            action(&test.ctx, "pageFile", Value::Null),
            Err(Refusal::Unknown)
        );
    }
}
