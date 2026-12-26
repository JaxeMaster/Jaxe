//! `logs\settings-<stamp>.txt`: what a start used, for the player and for people who help.

use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::addons::{self, Prepared};
use crate::ctx::Ctx;
use crate::hardware::{Gen, Hardware};
use crate::launch::Plan;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::{files, reports};

pub struct Run<'a> {
    pub settings: &'a Settings,
    pub hardware: &'a Hardware,
    pub engine: &'a Path,
    pub engine_hash: &'a str,
    pub plan: &'a Plan,
    pub env: &'a Pairs,
    pub has_flare: bool,
    pub flicker: Option<&'a str>,
    pub input: Option<&'a Path>,
    pub mode: &'static str,
    pub vise: &'a Prepared,
}

pub fn write(ctx: &Ctx, run: &Run, path: &Path) -> io::Result<()> {
    let mut text: String = lines(ctx, run).iter().map(|l| format!("{l}\r\n")).collect();
    if !text.is_ascii() {
        // Without the mark Windows PowerShell reads the file in the system's code page.
        text.insert(0, '\u{feff}');
    }
    files::write_whole(path, text.as_bytes())
}

fn generation(hardware: &Hardware) -> &'static str {
    match hardware.generation {
        Gen::Rdna4 => "RDNA4",
        Gen::Rdna35 => "RDNA3.5",
        Gen::Rdna3 => "RDNA3",
        Gen::Rdna2 => "RDNA2",
        Gen::Polaris => "Polaris",
        Gen::Other => "Other",
    }
}

fn lines(ctx: &Ctx, run: &Run) -> Vec<String> {
    static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]{1,6}\z").expect("a valid pattern")
    });
    let (hw, plan) = (run.hardware, run.plan);
    let layout = |value: fn(&crate::hardware::CpuLayout) -> u32| {
        hw.cpu_layout
            .as_ref()
            .map(value)
            .map(|n| n.to_string())
            .unwrap_or_default()
    };
    let old = run.engine.file_name().is_some_and(|name| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        name.contains("jaxe-rx6000")
    });
    let stamp = match old {
        true => super::engine::package_version(&ctx.install),
        false => String::new(),
    };
    let release = match RELEASE.is_match(&plan.release) {
        true => &plan.release,
        false => "unknown",
    };
    let mut lines = vec![
        format!(
            "{} | {} threads | {} GB RAM | {} {} {} GB",
            hw.cpu,
            hw.threads,
            hw.ram_gb,
            hw.gpu,
            generation(hw),
            hw.vram_gb
        ),
        plan.summary.clone(),
        format!(
            "cpuPolicy={} vendor={} cores={} fastest={} fastThreads={} classes={}",
            plan.cpu_policy,
            hw.cpu_vendor,
            layout(|c| c.cores),
            layout(|c| c.fast),
            layout(|c| c.fast_threads),
            layout(|c| c.classes)
        ),
        format!(
            "engine={} sha256={} rxStamp={} flareControl={}",
            run.engine.display(),
            run.engine_hash,
            stamp.trim(),
            if run.has_flare { "True" } else { "False" }
        ),
        format!(
            "release={release} mode={} startedUtc={}",
            run.mode,
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ")
        ),
        format!("shaderDirectory={}", shaders(ctx, run)),
        format!("command: {}", plan.cmd.join(" ")),
    ];
    lines.extend(run.flicker.map(str::to_owned));
    lines.extend(sorted(&plan.game).map(|(k, v)| format!("game: {k} = {v}")));
    let switches = sorted(run.env).filter(|(name, _)| *name != "JAXE_SAVE_IDENTITIES");
    lines.extend(switches.map(|(name, value)| switch(run, name, value)));
    lines.extend(
        run.vise
            .deployed_mods
            .iter()
            .map(|name| format!("deployed mod: {name}")),
    );
    if run.vise.vise_wanted {
        lines.extend(addons::vise_info(ctx, run.vise.menus.vise));
    } else {
        let why = match run.settings.on("ModMenu") {
            true => "vise: left out (multiplayer compatibility file is missing)",
            false => "vise: off",
        };
        lines.push(why.to_owned());
    }
    lines
}

fn sorted(pairs: &Pairs) -> impl Iterator<Item = (&str, &str)> {
    let mut all: Vec<_> = pairs.iter().collect();
    all.sort_by_key(|(name, _)| name.to_ascii_lowercase());
    all.into_iter()
}

/// The engine gets the value as it is. The file only keeps what helps.
fn switch(run: &Run, name: &str, value: &str) -> String {
    match run.input {
        _ if value.contains(['\r', '\n']) => format!("{name}=<redacted>"),
        Some(input) if name == "JAXE_INPUT_SCRIPT" => format!("{name}={}", input.display()),
        _ => reports::protect_secrets(&format!("{name}={value}")),
    }
}

/// The folder of the shaders that replace the game's own.
fn shaders(ctx: &Ctx, run: &Run) -> String {
    static OWN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|;)\s*JAXE_SHADER_REPLACE=").expect("a valid pattern")
    });
    match run.env.get("JAXE_SHADER_REPLACE") {
        _ if OWN.is_match(run.settings.get("Extra")) => "<custom>".to_owned(),
        Some(folder) => folder.to_owned(),
        None => ctx
            .install
            .bin()
            .join("shader-replace")
            .display()
            .to_string(),
    }
}
