//! Resizable BAR and direct GPU uploads: what the engine's `gpu-probe` reports, and what that means for the player.

use std::sync::OnceLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;
use serde::Serialize;

use super::detect::{generation, same};
use super::{Adapter, Hardware};
use crate::text;
use crate::text::{Arg, Text};

/// https://devblogs.microsoft.com/directx/agility-sdk-1-613-0/
/// The build is a prerequisite. Only D3D12 can report capability on this adapter.
const DIRECT_BUILD: u32 = 26080;
pub const REQUIREMENTS: &str = "https://devblogs.microsoft.com/directx/agility-sdk-1-613-0/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Full,
    Partial,
    Limited,
    /// The CPU and the GPU share memory.
    Shared,
    /// A software, virtual or remote adapter.
    Nonlocal,
    /// DirectX reports CPU access, without a size.
    Likely,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Good,
    Warn,
    Plain,
}

/// What `ConvertFrom-GpuProbe` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub label: Text,
    pub tip: Vec<Text>,
    pub tone: Tone,
    pub state: State,
    pub gpu: String,
    /// `yes`, `no` or `unknown`.
    pub upload: String,
    /// `1002:73DF`; empty from an older engine.
    pub pci: String,
    /// `discrete`, `uma`, `software`, `remote` or `unknown`; empty from an older engine.
    pub kind: String,
    pub dedicated_mb: u32,
}

struct Patterns {
    dxgi: Regex,
    gpu: Regex,
    vulkan: Regex,
    problem: Regex,
    error: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let line = |text: &str| Regex::new(&format!("(?m)^{text}")).expect("a valid pattern");
        Patterns {
            dxgi: line(
                r"JAXE_DXGI\t(discrete|uma|software|remote|unknown)\t([0-9A-F]{4}:[0-9A-F]{4})\t(\d+)\t(yes|no|unknown)\t([^\t\r\n]+)",
            ),
            gpu: line(
                r"JAXE_GPU\t(full|partial|limited|shared|unknown)\t(\d+)\t(\d+)\t(yes|no|unknown)\t([^\t\r\n]+)",
            ),
            vulkan: line(
                r"JAXE_VK\t(discrete|integrated|virtual|cpu|other)\t(\d+\.\d+\.\d+)\t([^\t\r\n]*)",
            ),
            problem: line(r"JAXE_VK_ERROR\t([^\r\n]+)"),
            error: line(r"JAXE_GPU_ERROR\t([^\r\n]+)"),
        }
    })
}

/// Why DirectX found no GPU, when the engine says so.
pub fn error(text: &str) -> Option<Text> {
    let found = patterns().error.captures(text)?;
    Some(text!("hardware.noGpu", &found[1]))
}

/// `ConvertFrom-GpuProbe`. `failure`: how the check ended when its report is not complete.
pub fn parse(text: &str, failure: &Text) -> Option<Probe> {
    // Older engines only print JAXE_GPU. New ones print DXGI before loading Vulkan.
    let part = |found: &Option<regex::Captures>, i: usize| {
        found.as_ref().map_or_else(String::new, |f| f[i].to_owned())
    };
    let dx = patterns().dxgi.captures(text);
    let record = patterns().gpu.captures(text);
    let vk = patterns().vulkan.captures(text);
    let said = patterns().problem.captures(text);
    let mut reason = said.map(|found| text!("hardware.line", &found[1]));
    let (kind, vk_kind) = (part(&dx, 1), part(&vk, 1));
    let (values, mut state, mapped) = if record.is_some() {
        let state = match part(&record, 1).as_str() {
            "full" => State::Full,
            "partial" => State::Partial,
            "limited" => State::Limited,
            "shared" => State::Shared,
            _ => State::Unknown,
        };
        (&record, state, part(&record, 2))
    } else if dx.is_some() {
        reason = Some(text!("hardware.vulkanUnfinished", failure.clone()));
        (&dx, State::Unknown, String::new())
    } else {
        return None;
    };
    let (total, upload, gpu) = (part(values, 3), part(values, 4), part(values, 5));

    let discrete = |kind: &str| kind == "discrete";
    let sort = if matches!(kind.as_str(), "software" | "remote")
        || matches!(vk_kind.as_str(), "virtual" | "cpu")
    {
        state = State::Nonlocal;
        if kind == "remote" || vk_kind == "virtual" {
            text!("hardware.typeRemote")
        } else {
            text!("hardware.typeSoftware")
        }
    } else if kind == "uma" || vk_kind == "integrated" || state == State::Shared {
        state = State::Shared;
        if vk_kind == "integrated" {
            text!("hardware.typeIntegrated")
        } else {
            text!("hardware.typeShared")
        }
    } else if discrete(&kind) || discrete(&vk_kind) || state != State::Unknown {
        text!("hardware.typeDedicated")
    } else {
        text!("hardware.typeUnknown")
    };

    let mut tip = vec![
        text!("hardware.tipGpu", &gpu, sort.clone()),
        text!("hardware.tipUpload", &upload),
    ];
    if let Some(vk) = &vk {
        tip.push(text!("hardware.tipVulkan", &vk[2], &vk[1]));
        if !vk[3].is_empty() {
            tip.push(text!("hardware.tipVulkanDriver", &vk[3]));
        }
    }
    if !mapped.is_empty() && mapped != "0" {
        tip.push(text!("hardware.tipVisible", &mapped));
    }
    if total != "0" {
        tip.push(text!("hardware.tipDedicated", &total));
    }
    if state == State::Unknown {
        if reason.is_none() {
            reason = Some(if total == "0" {
                text!("hardware.noSize")
            } else if discrete(&vk_kind) {
                text!("hardware.noHeap")
            } else if !vk_kind.is_empty() {
                text!("hardware.notIdentified")
            } else {
                text!("hardware.noMeasurement")
            });
        }
        // On discrete hardware GPU upload support implies CPU-accessible VRAM. It cannot tell us a size, and UMA GPUs
        // can support uploads too.
        if discrete(&kind) && upload == "yes" && (vk_kind.is_empty() || discrete(&vk_kind)) {
            state = State::Likely;
            tip.push(text!("hardware.tipLikely"));
        }
    }
    tip.extend(reason);

    let label = match state {
        State::Full => text!("hardware.full"),
        State::Partial => text!("hardware.partial"),
        State::Limited => text!("hardware.limited"),
        State::Shared if vk_kind == "integrated" => text!("hardware.integrated"),
        State::Shared => text!("hardware.shared"),
        State::Nonlocal => sort,
        State::Likely => text!("hardware.likely"),
        State::Unknown if dx.is_none() => text!("hardware.unknown"),
        State::Unknown if record.is_none() || vk.is_none() => text!("hardware.vulkanFailed"),
        State::Unknown if total == "0" => text!("hardware.sizeMissing"),
        State::Unknown => text!("hardware.noReading"),
    };
    // A missing DirectX feature says nothing about the measured VRAM window.
    let tone = match state {
        State::Full => Tone::Good,
        State::Limited | State::Partial | State::Shared | State::Nonlocal => Tone::Warn,
        State::Likely | State::Unknown => Tone::Plain,
    };
    Some(Probe {
        label: text!("hardware.rebar", label),
        tip,
        tone,
        state,
        gpu,
        upload,
        pci: part(&dx, 2),
        kind,
        dedicated_mb: part(&dx, 3).parse().unwrap_or(0),
    })
}

/// The adapters Windows lists with this `vendor:device`. Two cards of the same model share it.
fn matching<'a>(adapters: &'a [Adapter], pci: &str) -> Vec<&'a Adapter> {
    let (vendor, device) = pci.split_once(':').unwrap_or_default();
    let start = format!(r"PCI\VEN_{vendor}&DEV_{device}&").to_lowercase();
    adapters
        .iter()
        .filter(|adapter| adapter.pnp_id.to_lowercase().starts_with(&start))
        .collect()
}

/// `Update-ProfileAdapter`: the hardware with the adapter the engine selected, or `None` when that says nothing new.
/// Only a local GPU counts, and never the size of the CPU-visible heap.
pub fn correct(hardware: &Hardware, probe: &Probe) -> Option<Hardware> {
    let discrete = probe.kind == "discrete";
    if probe.gpu.is_empty()
        || !(discrete || probe.kind == "uma")
        || probe.state == State::Nonlocal
        || (discrete && probe.state == State::Shared)
    {
        return None;
    }
    let vram_gb = if discrete {
        (f64::from(probe.dedicated_mb) / 1024.0).round_ties_even() as u32
    } else {
        0
    };
    if discrete && vram_gb == 0 {
        return None;
    }
    let is_amd = probe.pci.starts_with("1002:");
    let generation = generation(&probe.gpu);
    if same(&hardware.gpu, &probe.gpu)
        && hardware.vram_gb == vram_gb
        && hardware.is_amd == is_amd
        && hardware.generation == generation
    {
        return None;
    }
    let driver = match matching(&hardware.adapters, &probe.pci)[..] {
        [adapter] => adapter.driver.clone(),
        _ => String::new(),
    };
    Some(Hardware {
        gpu: probe.gpu.clone(),
        generation,
        is_amd,
        driver,
        vram_gb,
        ..hardware.clone()
    })
}

/// How Windows was started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Boot {
    #[default]
    Unknown,
    Legacy,
    Uefi,
}

/// What `Get-RebarSystem` returns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct System {
    /// 0 when unknown.
    pub build: u32,
    /// `Windows 11 24H2`.
    pub windows: String,
    pub boot: Boot,
}

/// `Get-RebarSystem`, over the values of `Windows NT\CurrentVersion` and `GetFirmwareType`.
pub fn system(build: &str, kind: &str, version: &str, firmware: Option<u32>) -> System {
    let mut windows = "Windows".to_owned();
    let number = build.trim().parse().ok();
    // ProductName can still say Windows 10 on Windows 11. Use the actual build number.
    if let Some(number) = number {
        if same(kind, "Client") {
            windows += match number {
                22000.. => " 11",
                10240.. => " 10",
                _ => "",
            };
        }
        if !version.is_empty() {
            windows = format!("{windows} {version}");
        }
    }
    System {
        build: number.unwrap_or(0),
        windows,
        boot: match firmware {
            Some(1) => Boot::Legacy,
            Some(2) => Boot::Uefi,
            _ => Boot::Unknown,
        },
    }
}

struct Driver {
    text: Text,
    old: bool,
    /// Windows' name of the adapter, empty when none was found.
    name: String,
}

/// `Get-RebarDriver`. Matches the selected adapter even if the launcher profiled a different one.
fn driver(probe: &Probe, hardware: &Hardware, today: NaiveDate) -> Driver {
    let adapters = &hardware.adapters;
    let found = if probe.pci.is_empty() {
        let named = |a: &&Adapter| !a.name.is_empty() && same(&a.name, &probe.gpu);
        adapters.iter().filter(named).collect()
    } else {
        matching(adapters, &probe.pci)
    };
    let (version, date, name) = match found[..] {
        [one] => (&one.driver, one.driver_date.as_str(), one.name.clone()),
        [] if adapters.is_empty() && probe.pci.is_empty() && same(&hardware.gpu, &probe.gpu) => {
            (&hardware.driver, "", String::new())
        }
        _ => {
            let why = if found.is_empty() {
                text!("hardware.driverNone")
            } else {
                text!("hardware.driverMany")
            };
            return Driver {
                text: text!("hardware.driverUnavailable", why),
                old: false,
                name: String::new(),
            };
        }
    };
    let version = if version.is_empty() {
        Arg::from(text!("hardware.driverNoVersion"))
    } else {
        Arg::from(version)
    };
    let days = date
        .parse::<NaiveDate>()
        .ok()
        .filter(|date| date.year() >= 1990)
        .map(|date| (today - date).num_days());
    let age = match days {
        None => text!("hardware.dateNone"),
        Some(..0) => text!("hardware.dateFuture", date),
        Some(0) => text!("hardware.dateToday", date),
        Some(1) => text!("hardware.dateYesterday", date),
        Some(days @ ..=180) => text!("hardware.dateDays", date, &days),
        Some(days) => text!("hardware.dateOld", date, &days),
    };
    Driver {
        text: text!("hardware.driver", version, age),
        old: days.is_some_and(|days| days > 180),
        name,
    }
}

/// Whose pages help with this GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Amd,
    Nvidia,
    Intel,
    Other,
}

impl Maker {
    pub fn of(gpu: &str) -> Self {
        let gpu = gpu.to_lowercase();
        let has = |names: &[&str]| names.iter().any(|name| gpu.contains(name));
        if has(&["amd", "radeon"]) {
            Self::Amd
        } else if has(&["nvidia", "geforce"]) {
            Self::Nvidia
        } else if has(&["intel"]) {
            Self::Intel
        } else {
            Self::Other
        }
    }

    fn guide_name(self) -> Text {
        match self {
            Self::Amd => text!("hardware.guideAmd"),
            Self::Nvidia => text!("hardware.guideNvidia"),
            Self::Intel => text!("hardware.guideIntel"),
            Self::Other => text!("hardware.guideOther"),
        }
    }

    /// Where the player can see for themselves whether ReBAR is on.
    fn verify(self) -> Text {
        match self {
            Self::Amd => text!("hardware.verifyAmd"),
            Self::Nvidia => text!("hardware.verifyNvidia"),
            Self::Intel => text!("hardware.verifyIntel"),
            Self::Other => text!("hardware.verifyOther"),
        }
    }

    pub fn guide(self) -> &'static str {
        match self {
            Self::Amd => "https://www.amd.com/en/resources/support-articles/faqs/DH3-020.html",
            Self::Nvidia => {
                "https://www.nvidia.com/en-us/geforce/news/geforce-rtx-30-series-resizable-bar-support/"
            }
            Self::Intel => {
                "https://www.intel.com/content/www/us/en/support/articles/000090831/graphics.html"
            }
            Self::Other => "https://microsoft.github.io/DirectX-Specs/d3d/D3D12GPUUploadHeaps.html",
        }
    }

    pub fn drivers(self) -> Option<&'static str> {
        match self {
            Self::Amd => Some("https://www.amd.com/en/support/download/drivers.html"),
            Self::Nvidia => Some("https://www.nvidia.com/en-us/drivers/"),
            Self::Intel => Some("https://www.intel.com/content/www/us/en/support/detect.html"),
            Self::Other => None,
        }
    }
}

/// What the window shows: `Get-RebarDetails`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub state: State,
    pub label: Text,
    pub tone: Tone,
    pub tip: Vec<Text>,
    /// What needs attention, for the button.
    pub notice: Vec<Text>,
    /// Advice about the PC's firmware.
    pub firmware: Option<Text>,
    pub old_driver: bool,
    pub uploads: Text,
    /// Whether the uploads are a warning.
    pub uploads_warn: bool,
    pub action: Text,
    /// What the state means, in the dialog.
    pub meaning: Text,
    pub guide: Text,
    /// Whether there is a page with drivers for this GPU.
    pub has_drivers: bool,
    #[serde(skip)]
    pub maker: Maker,
}

impl Details {
    /// The label and all readings, in English.
    pub fn report(&self) -> String {
        let lines = std::iter::once(&self.label).chain(&self.tip);
        lines.map(Text::english).collect::<Vec<_>>().join("\r\n")
    }
}

/// A check without a result. A missing engine, timeout or failed driver query cannot establish that ReBAR is off.
pub fn failed(failure: Text, hardware: &Hardware) -> Probe {
    let mut tip = vec![failure];
    if !hardware.gpu.is_empty() {
        tip.push(text!("hardware.tipUnverified", &hardware.gpu));
    }
    Probe {
        label: text!("hardware.rebar", text!("hardware.checkFailed")),
        tip,
        tone: Tone::Plain,
        state: State::Unknown,
        gpu: hardware.gpu.clone(),
        upload: "unknown".into(),
        pci: String::new(),
        kind: String::new(),
        dedicated_mb: 0,
    }
}

/// `Get-RebarDetails`.
pub fn details(probe: &Probe, system: &System, hardware: &Hardware, today: NaiveDate) -> Details {
    let os = if system.build > 0 {
        text!("hardware.windowsBuild", &system.windows, &system.build)
    } else {
        text!("hardware.windowsUnknown")
    };
    let boot = match system.boot {
        Boot::Unknown => text!("hardware.unknown"),
        Boot::Legacy => text!("hardware.bootLegacy"),
        Boot::Uefi => text!("hardware.bootUefi"),
    };
    let driver = driver(probe, hardware, today);
    let mut tip = probe.tip.clone();
    tip.extend([
        os.clone(),
        text!("hardware.boot", boot),
        driver.text.clone(),
    ]);
    if !probe.pci.is_empty() {
        tip.push(text!("hardware.tipPci", &probe.pci));
        if !driver.name.is_empty() && !same(&driver.name, &probe.gpu) {
            tip.push(text!("hardware.tipWindowsName", &driver.name));
        }
    }
    let mut notice = vec![];
    let known = !hardware.gpu.is_empty() && !probe.gpu.is_empty();
    if known && !same(&hardware.gpu, &probe.gpu) && !same(&hardware.gpu, &driver.name) {
        notice.push(text!("hardware.uses", &probe.gpu));
        tip.push(text!("hardware.tipOther", &hardware.gpu));
    } else if hardware.adapters.len() > 1 || (!probe.pci.is_empty() && driver.name.is_empty()) {
        let others: Vec<_> = hardware
            .adapters
            .iter()
            .map(|adapter| adapter.name.as_str())
            .filter(|name| !name.is_empty())
            .filter(|name| !same(name, &probe.gpu) && !same(name, &driver.name))
            .collect();
        if !others.is_empty() {
            tip.push(text!("hardware.tipAlso", &others.join(", ")));
        }
    }
    if driver.old {
        notice.push(text!("hardware.checkDriver"));
    }
    if matches!(probe.state, State::Shared | State::Nonlocal) {
        tip.push(text!("hardware.tipDedicatedCard"));
    }
    let small = matches!(probe.state, State::Limited | State::Partial);
    let firmware = small.then(|| match system.boot {
        Boot::Legacy => text!("hardware.firmwareLegacy"),
        Boot::Uefi => text!("hardware.firmwareUefi"),
        Boot::Unknown => text!("hardware.firmwareUnknown"),
    });
    let (uploads, action) = uploads(probe, system.build, os);
    let maker = Maker::of(&probe.gpu);
    let verify = maker.verify();
    let meaning = match probe.state {
        State::Full => text!("hardware.meaningFull"),
        State::Partial => text!("hardware.meaningPartial", verify),
        State::Limited => text!("hardware.meaningLimited", verify),
        State::Shared => text!("hardware.meaningShared"),
        State::Nonlocal => text!("hardware.meaningNonlocal"),
        State::Likely => text!("hardware.meaningLikely", verify),
        State::Unknown => text!("hardware.meaningUnknown", verify),
    };
    Details {
        state: probe.state,
        label: probe.label.clone(),
        tone: probe.tone,
        tip,
        notice,
        firmware,
        old_driver: driver.old,
        uploads,
        uploads_warn: probe.upload == "no",
        action,
        meaning,
        guide: maker.guide_name(),
        has_drivers: maker.drivers().is_some(),
        maker,
    }
}

/// Whether the engine can write to the GPU's memory directly, and what to do about it.
fn uploads(probe: &Probe, build: u32, os: Text) -> (Text, Text) {
    let unavailable = text!("hardware.uploadsUnavailable");
    match (probe.upload.as_str(), build, probe.state) {
        ("yes", ..) => (
            text!("hardware.uploadsSupported"),
            text!("hardware.actionSupported"),
        ),
        ("no", 0, _) => (unavailable, text!("hardware.actionBuild", &DIRECT_BUILD)),
        ("no", ..DIRECT_BUILD, _) => (
            text!("hardware.uploadsWindows"),
            text!("hardware.actionWindows", os, &DIRECT_BUILD),
        ),
        ("no", _, State::Shared | State::Nonlocal) => {
            (unavailable, text!("hardware.actionAdapter"))
        }
        ("no", _, State::Limited | State::Partial) => (unavailable, text!("hardware.actionRebar")),
        ("no", ..) => (unavailable, text!("hardware.actionGpu")),
        _ => (
            text!("hardware.uploadsUnverified"),
            text!("hardware.actionUnverified"),
        ),
    }
}
