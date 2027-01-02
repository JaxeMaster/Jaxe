//! Worker threads that suit the processor: `Get-CpuWorkerPlan` and `Get-CpuBalance`.

use std::fs;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use crate::hardware::{CpuLayout, Hardware};
use crate::install::Install;
use crate::pairs::Pairs;
use crate::settings::Settings;

use super::{CpuTrial, Run, intel};

/// The camera of the benchmark that a saved first run was measured with.
const CAMERA: &str = "detached-v2";

pub struct WorkerPlan {
    /// `Ryzen`, `Intel Core` or `Intel hybrid`.
    pub profile: &'static str,
    /// Changes when the decision of an earlier benchmark no longer fits.
    pub id: String,
    pub flags: Pairs,
}

fn matches(pattern: &'static OnceLock<Regex>, text: &'static str, value: &str) -> bool {
    pattern
        .get_or_init(|| Regex::new(text).expect("a valid pattern"))
        .is_match(value)
}

/// Whether the counts agree with each other and with the number of processors.
fn is_sound(c: &CpuLayout, threads: u32) -> bool {
    let one_class = c.classes == 1;
    if c.threads != threads
        || c.cores < 1
        || c.cores > threads
        || threads > 2 * c.cores
        || threads > 64
        || c.fast < 1
        || c.fast > c.cores
        || (c.fast_threads != c.fast && c.fast_threads != 2 * c.fast)
        || !(1..=3).contains(&c.classes)
        || one_class != (c.fast == c.cores)
    {
        return false;
    }
    if one_class {
        return c.fast_threads == threads && c.middle == 0;
    }
    let others = c.cores - c.fast;
    let Some(their_threads) = threads.checked_sub(c.fast_threads) else {
        return false;
    };
    (1..=others).contains(&c.middle)
        && (c.classes == 2) == (c.middle == others)
        && (others..=2 * others).contains(&their_threads)
}

/// `Get-CpuWorkerPlan`. The vendor, product family and usable topology must agree. The graphics card only affects the
/// existing Radeon driver ceiling. No profile writes an affinity mask.
pub fn worker_plan(hw: &Hardware) -> Option<WorkerPlan> {
    let c = hw.cpu_layout.as_ref()?;
    if !is_sound(c, hw.threads) {
        return None;
    }
    let (profile, flags) = match hw.cpu_vendor.to_ascii_lowercase().as_str() {
        "authenticamd" => ("Ryzen", ryzen(hw, c)?),
        "genuineintel" => intel_core(hw, c)?,
        _ => return None,
    };
    if flags.is_empty() {
        return None;
    }
    let CpuLayout {
        cores,
        fast,
        fast_threads,
        classes,
        middle,
        ..
    } = c;
    let vendor = &hw.cpu_vendor;
    let amd = super::boolean(hw.is_amd);
    let id =
        format!("cpu-v4|{profile}|{vendor}|{amd}|{cores}|{fast}|{fast_threads}|{classes}|{middle}");
    Some(WorkerPlan { profile, id, flags })
}

fn ryzen(hw: &Hardware, c: &CpuLayout) -> Option<Pairs> {
    static FAMILY: OnceLock<Regex> = OnceLock::new();
    static OTHER: OnceLock<Regex> = OnceLock::new();
    static MEASURED: OnceLock<Regex> = OnceLock::new();
    static CORES: OnceLock<Regex> = OnceLock::new();
    let t = hw.threads;
    if !matches(&FAMILY, r"(?i)\bRyzen\b", &hw.cpu)
        || matches(&OTHER, r"(?i)\b(Threadripper|Intel)\b", &hw.cpu)
        // Sized for two threads per physical core. With SMT off, Auto stays even if the logical count fits a smaller
        // chip.
        || !matches!(c.cores, 4 | 6 | 8)
        || t != 2 * c.cores
    {
        return None;
    }
    let cores = CORES.get_or_init(|| Regex::new(r"(?i)\b(\d+)-Core\b").expect("a valid pattern"));
    if let Some(named) = cores.captures(&hw.cpu)
        && named[1].parse() != Ok(c.cores)
    {
        return None;
    }
    let mut flags = Pairs::from_iter([
        ("JAXE_SUBRENDER_WORKERS", "5".to_owned()),
        ("JAXE_PRELOAD_THREADS", (t / 3).to_string()),
        ("JAXE_APU_WORKERS", (t / 4).to_string()),
    ]);
    // Measured on this model: its job threads no longer hold up command recording.
    if matches(&MEASURED, r"(?i)\b9800X3D\b", &hw.cpu) {
        flags.set("JAXE_TITLE_PRIO_CLAMP", "normal");
    }
    Some(flags)
}

fn intel_core(hw: &Hardware, c: &CpuLayout) -> Option<(&'static str, Pairs)> {
    static OTHER: OnceLock<Regex> = OnceLock::new();
    if matches(
        &OTHER,
        r"(?i)\b(Ryzen|Xeon|Pentium|Celeron|Atom)\b",
        &hw.cpu,
    ) {
        return None;
    }
    let t = hw.threads;
    let sku = intel::model(&hw.cpu)?;
    if c.fast != sku.fast
        || c.cores != sku.fast + sku.efficient + sku.low_power
        || (t != c.cores && t != sku.threads)
        || (c.classes == 3 && (sku.efficient != c.middle || sku.low_power == 0))
    {
        return None;
    }
    // Never increase Auto or bypass the Radeon Auto cap by supplying a number.
    let auto = if t <= 12 {
        (t / 2).max(2)
    } else {
        (3 * t / 4).min(24)
    };
    let auto = if hw.is_amd { auto.min(8) } else { auto };
    let mut flags = Pairs::default();
    let (profile, compile) = if c.classes == 1 {
        if t != 2 * c.cores {
            return None;
        }
        // Offload Opus only on small uniform CPUs. Larger chips and hybrids retain the engine's audio and recording
        // choices.
        if c.cores <= 6 {
            flags.set("JAXE_APU_WORKERS", 1);
        }
        ("Intel Core", c.cores.saturating_sub(2).max(2))
    } else {
        if t != c.fast_threads + c.cores - c.fast {
            return None;
        }
        if t > 16 {
            let most = match hw.ram_gb {
                1..=16 => 4,
                17..=24 => 6,
                _ => 8,
            };
            let storage = (t / 4).min(most);
            if storage < 8 {
                flags.set("JAXE_DSTORAGE_WORKERS", storage);
            }
        }
        // One compiler per fast core plus one per pair of cores in the next class, without SMT siblings or a third
        // (low-power) class. Windows can merge the efficient and low-power cores into one class: with both, only
        // ordinary efficient cores count.
        let next = if sku.efficient > 0 {
            sku.efficient
        } else {
            c.middle
        };
        ("Intel hybrid", (c.fast + next / 2).max(2))
    };
    // Measured on individual models. They do not transfer to suffix variants or to layouts with HT turned off.
    if t == sku.threads {
        match sku.name {
            "i5-12400F" => flags.set("JAXE_HELPER_PRIORITY", "above"),
            "i5-12600K" => flags.set("JAXE_SUBMIT_AHEAD_PRIORITY", "above"),
            "i5-13500H" => flags.set("JAXE_TITLE_PRIO_CLAMP", "normal"),
            "i5-13600KF" => flags.set("JAXE_SUBRENDER_ORDER", "1"),
            _ => {}
        }
    }
    if compile < auto {
        flags.set("JAXE_PRELOAD_THREADS", compile);
    }
    Some((profile, flags))
}

/// `Get-CpuBalance`: whether to balance, and what a benchmark run compares. Balancing is on at once; two ordinary
/// benchmark runs can override that for this hardware. Never starts another game and never uses play sessions.
pub fn balance(
    install: &Install,
    hw: &Hardware,
    s: &Settings,
    run: Run,
    plan: &WorkerPlan,
) -> (bool, Option<CpuTrial>) {
    let key = [
        plan.id.as_str(),
        &install.version(),
        &hw.cpu,
        &hw.threads.to_string(),
        &hw.ram_gb.to_string(),
        &hw.gpu,
        &hw.driver,
        s.get("WaveWidth"),
    ]
    .join("|");
    let saved = saved_balance(install).filter(|saved| {
        let own = field(saved, "Key").and_then(Value::as_str);
        own.is_some_and(|own| own.to_lowercase() == key.to_lowercase())
    });
    let get = |name: &str| saved.as_ref().and_then(|saved| field(saved, name));
    if let Some(enabled) = get("Enabled").and_then(Value::as_bool) {
        return (enabled, None);
    }
    // Only the standard route is compared, never custom measurements and overrides.
    if run != (Run::Bench { custom: false })
        || !s.get("Extra").is_empty()
        || !s.is("CompileThreads", "Auto")
        || install.root.join("bench").join("card-times").exists()
    {
        return (true, None);
    }
    // Older camera or lens settings used a different view. Completed decisions stay.
    let same_view = get("Camera")
        .and_then(Value::as_str)
        .is_some_and(|camera| camera.eq_ignore_ascii_case(CAMERA));
    let number = |name| get(name).and_then(Value::as_f64).filter(|n| *n > 0.0);
    let first = number("Fps").zip(number("Low")).filter(|_| same_view);
    (first.is_none(), Some(CpuTrial { key, first }))
}

fn saved_balance(install: &Install) -> Option<Value> {
    let bytes = fs::read(install.logs().join("cpu-balance.json")).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// A field whatever its case, as PowerShell finds it.
fn field<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    let mut fields = object.as_object()?.iter();
    fields
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}
