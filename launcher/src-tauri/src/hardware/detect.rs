//! What `Get-Hardware` makes of Windows' answers. No question to Windows here, so tests run the PowerShell functions on
//! the same answers.

use std::sync::OnceLock;

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeDelta, TimeZone};
use regex::Regex;

use super::{Adapter, CpuLayout, Gen, Hardware};

const GB: f64 = (1u64 << 30) as f64;

/// `Win32_Processor`.
#[derive(Clone, Debug, Default)]
pub struct Processor {
    pub name: String,
    pub maker: String,
    pub cores: u32,
    /// 0 when Windows does not say.
    pub enabled: u32,
    pub threads: u32,
}

/// `Win32_VideoController`.
#[derive(Clone, Debug, Default)]
pub struct Controller {
    pub adapter: Adapter,
    /// `AdapterRAM`: 32 bits, so at most 4 GB.
    pub memory: u32,
}

/// `Win32_PhysicalMemory`.
#[derive(Clone, Debug, Default)]
pub struct Module {
    pub capacity: u64,
    /// `ConfiguredClockSpeed`, 0 when unknown.
    pub speed: u32,
}

/// The records of `GetLogicalProcessorInformationEx` and the process's processors.
#[derive(Clone, Debug, Default)]
pub struct Cores {
    pub records: Vec<u8>,
    pub allowed: u64,
}

/// Everything Windows was asked.
#[derive(Clone, Debug, Default)]
pub struct Readings {
    pub processors: Vec<Processor>,
    pub threads: u32,
    pub controllers: Vec<Controller>,
    /// `DriverDesc` and `HardwareInformation.qwMemorySize` of the display drivers.
    pub drivers: Vec<(String, u64)>,
    pub memory: u64,
    pub modules: Vec<Module>,
    pub cores: Option<Cores>,
}

fn matches(pattern: &'static OnceLock<Regex>, text: &'static str, name: &str) -> bool {
    pattern
        .get_or_init(|| Regex::new(text).expect("a valid pattern"))
        .is_match(name)
}

macro_rules! is_match {
    ($pattern:literal, $name:expr) => {{
        static PATTERN: OnceLock<Regex> = OnceLock::new();
        matches(&PATTERN, $pattern, $name)
    }};
}

/// `Get-GpuGeneration`.
pub fn generation(name: &str) -> Gen {
    if is_match!(r"(?i)\bRX\s*(?:4[56789]0|5[56789]0)(?:X|D|M)?\b", name) {
        Gen::Polaris
    } else if is_match!(r"(?i)RX\s*9\d{3}", name) {
        Gen::Rdna4
    } else if is_match!(r"(?i)\bRX\s*7[0-9]{3}(?:M|S|XT|XTX|MXT|GRE)?\b", name) {
        Gen::Rdna3
    } else if is_match!(r"(?i)RX\s*6\d{3}", name) {
        Gen::Rdna2
    } else if is_match!(r"(?i)Radeon\s*(8\d{2}0S|8\d0M)", name) {
        Gen::Rdna35
    } else {
        Gen::Other
    }
}

/// `[math]::Round($bytes / 1GB)`: half goes to the even number.
pub fn gigabytes(bytes: u64) -> u32 {
    (bytes as f64 / GB).round_ties_even() as u32
}

/// `Get-RamNotice`: a text key.
pub fn ram_notice(modules: &[Module]) -> Option<&'static str> {
    let known: Vec<_> = modules.iter().filter(|m| m.capacity > 0).collect();
    let first = known.first()?;
    if known.len() == 1 {
        return Some("ram.one");
    }
    let mut speeds = known.iter().map(|m| m.speed).filter(|speed| *speed > 0);
    let speed = speeds.next();
    let mixed =
        speeds.any(|s| Some(s) != speed) || known.iter().any(|m| m.capacity != first.capacity);
    mixed.then_some("ram.mixed")
}

/// `Get-CpuLayout`.
pub fn cpu_layout(
    processors: &[Processor],
    threads: u32,
    cores: Option<&Cores>,
) -> Option<CpuLayout> {
    let [cpu] = processors else { return None };
    let all_on = cpu.enabled == 0 || cpu.enabled == cpu.cores;
    if !all_on || threads != cpu.threads || threads > 64 || cpu.cores == 0 {
        return None;
    }
    let cores = cores?;
    parse_cores(&cores.records, cores.allowed)
        .filter(|layout| layout.cores == cpu.cores && layout.threads == threads)
}

/// `[jaxeLauncher.CpuLayout]::Parse`: RelationProcessorCore records on x64, with a single GROUP_AFFINITY per core.
pub fn parse_cores(records: &[u8], allowed: u64) -> Option<CpuLayout> {
    if records.is_empty() || allowed == 0 {
        return None;
    }
    let short = |at: usize| u16::from_le_bytes([records[at], records[at + 1]]);
    let int = |at: usize| i32::from_le_bytes(records[at..at + 4].try_into().expect("four bytes"));
    let mut seen = 0u64;
    // For each efficiency class: its cores and the threads each of them has.
    let mut classes = [(0u32, 0u32); 256];
    let mut layout = CpuLayout::default();
    let mut at = 0;
    while at < records.len() {
        let left = records.len() - at;
        if left < 48 || int(at) != 0 {
            return None;
        }
        let size = usize::try_from(int(at + 4)).ok()?;
        if size < 48 || size > left || short(at + 30) != 1 || short(at + 40) != 0 {
            return None;
        }
        let mask = u64::from_le_bytes(records[at + 32..at + 40].try_into().expect("eight bytes"));
        if mask == 0 || seen & mask != 0 {
            return None;
        }
        seen |= mask;
        let width = mask.count_ones();
        let (count, widths) = &mut classes[usize::from(records[at + 9])];
        if width > 2 || (*count != 0 && *widths != width) {
            return None;
        }
        *count += 1;
        *widths = width;
        layout.cores += 1;
        layout.threads += width;
        at += size;
    }
    if seen != allowed {
        return None;
    }
    let mut found = classes.iter().rev().filter(|(count, _)| *count > 0);
    let (fast, width) = *found.next()?;
    layout.fast = fast;
    layout.fast_threads = fast * width;
    layout.middle = found.clone().next().map_or(0, |(count, _)| *count);
    layout.classes = 1 + found.count() as u32;
    Some(layout)
}

/// A date of WMI, `20240115000000.000000-000`, as `yyyy-MM-dd` in the given time zone. Empty when it is none.
pub fn local_date(wmi: &str, zone: &impl TimeZone) -> String {
    let parse = || -> Option<DateTime<FixedOffset>> {
        let time = NaiveDateTime::parse_from_str(wmi.get(..14)?, "%Y%m%d%H%M%S").ok()?;
        // Minutes from UTC, with the sign.
        let minutes: i64 = wmi.get(21..25)?.parse().ok()?;
        Some((time - TimeDelta::minutes(minutes)).and_utc().into())
    };
    parse().map_or_else(String::new, |time| {
        time.with_timezone(zone).date_naive().to_string()
    })
}

/// `Get-Hardware`.
pub fn hardware(readings: &Readings) -> Hardware {
    let controllers = &readings.controllers;
    let usual = |c: &&Controller| {
        is_match!(r"(?i)AMD|Radeon|NVIDIA|GeForce|Intel.*Arc", &c.adapter.name)
            && !is_match!(r"(?i)Graphics$", &c.adapter.name)
    };
    let none = Controller::default();
    let gpu = controllers
        .iter()
        .find(usual)
        .or_else(|| controllers.first())
        .unwrap_or(&none);
    let name = &gpu.adapter.name;
    // Real VRAM size: Win32_VideoController caps at 4 GB, the driver key has the 64-bit value.
    let mut vram = readings
        .drivers
        .iter()
        .filter(|(driver, _)| !name.is_empty() && same(driver, name))
        .map(|(_, bytes)| *bytes)
        .max()
        .unwrap_or(0);
    // A saturated 32-bit reading cannot distinguish 4 GB from a larger card. Treat it as unknown until the engine
    // reports its dedicated capacity.
    if vram == 0 && u64::from(gpu.memory) < (4 << 30) - (256 << 20) {
        vram = u64::from(gpu.memory);
    }
    let first = readings.processors.first();
    Hardware {
        gpu: name.clone(),
        generation: generation(name),
        is_amd: is_match!(r"(?i)AMD|Radeon", name),
        driver: gpu.adapter.driver.clone(),
        adapters: controllers.iter().map(|c| c.adapter.clone()).collect(),
        vram_gb: gigabytes(vram),
        classic_vram_gb: (vram == 0 && gpu.memory > 0).then(|| gigabytes(gpu.memory.into())),
        ram_gb: gigabytes(readings.memory),
        ram_notice: ram_notice(&readings.modules),
        threads: readings.threads,
        cpu: first.map_or_else(String::new, |cpu| cpu.name.trim().to_owned()),
        cpu_vendor: first.map_or_else(String::new, |cpu| cpu.maker.trim().to_owned()),
        cpu_layout: cpu_layout(
            &readings.processors,
            readings.threads,
            readings.cores.as_ref(),
        ),
    }
}

/// `-eq` for names.
pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_date_is_the_day_it_is_here() {
        let zone = |hours: i32| FixedOffset::east_opt(hours * 3600).unwrap();
        let midnight = "20240115000000.000000-000";
        assert_eq!(local_date(midnight, &zone(1)), "2024-01-15");
        assert_eq!(local_date(midnight, &zone(-5)), "2024-01-14");
        assert_eq!(
            local_date("20240115233000.000000-060", &zone(0)),
            "2024-01-16"
        );
        for none in ["", "********", "2024-01-15", "20241315000000.000000+000"] {
            assert_eq!(local_date(none, &zone(0)), "", "{none}");
        }
    }

    #[test]
    fn a_pc_that_answers_nothing_has_unknown_hardware() {
        assert_eq!(hardware(&Readings::default()), Hardware::default());
    }
}
