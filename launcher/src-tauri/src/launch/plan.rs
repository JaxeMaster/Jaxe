//! `Get-Launch`, in its order: later entries of the environment replace earlier ones in place.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::cli::Options;
use crate::ctx::Ctx;
use crate::hardware::{Gen, Hardware, detect};
use crate::install::Install;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::{files, neural, saves, themes, title};

use super::policy::{is_one_of, set_radeon_lighting, set_stream};
use super::profile::{series, series_profile};
use super::{BenchRun, CpuTrial, Menus, Opti, Plan, Run, Suited, Surroundings};
use super::{cpu, engine, links, profile};

/// What is known so far. The steps are methods, in `picture.rs` and `switches.rs`.
pub(super) struct Draft<'a> {
    pub install: &'a Install,
    pub options: &'a Options,
    pub around: &'a Surroundings,
    pub hw: &'a Hardware,
    pub s: Settings,
    pub run: Run,
    /// The older engine starts.
    pub old: bool,
    /// The RX 6000 shader package is used.
    pub rx_package: bool,
    /// The lighter tier.
    pub low: bool,
    /// The PS5 Pro's own preset has the detail.
    pub pro: bool,
    /// A Radeon the current engine's own improvements are measured on.
    pub rdna: bool,
    /// An RX 400 or 500 by both readings of the hardware, with the current engine.
    polaris: bool,
    /// Its own profile: *Auto*, and Advanced switches do not turn it off.
    pub polaris_auto: bool,
    pub legacy: super::legacy::Legacy,
    pub e: Pairs,
    pub game: Pairs,
    /// Advanced switches, applied last.
    pub extra: Pairs,
    pub console: String,
    pub size: String,
    pub rate: String,
    pub upscaler: String,
    pub quality: String,
    pub taa: String,
    pub frame_gen: String,
    pub opti: Option<Opti>,
    pub amdnr: Option<Pairs>,
    pub overlay: themes::Overlay,
    pub suited: Suited,
}

pub fn plan(
    ctx: &Ctx,
    hw: &Hardware,
    settings: &Settings,
    run: Run,
    menus: Option<Menus>,
    around: &Surroundings,
) -> Plan {
    let install = &ctx.install;
    let mut s = neural::resolve_quick(settings);
    let anr = super::anr::mode(s.get("Upscaler"));
    if anr.is_some() {
        s.set("Upscaler", "FSR");
    }
    if crate::start::exact::Variant::selection(s.get("Upscaler")).is_some() {
        s.set("Upscaler", "FSR");
        s.set("FsrVersion", "4.1 (FSR 4)");
    }
    let custom = neural::provider::selection(s.get("Upscaler"));
    if let Some(mode) = custom {
        s.set("Upscaler", "FSR");
        if mode != "dittosr" {
            s.set("FsrVersion", "4.1 (FSR 4)");
        }
    }
    // Ray reconstruction is hidden (no title call to replace): a value saved while it showed is not applied.
    s.set("AmdNrOtterRR", "Off");
    s.set("AmdNrRayRegen", "Off");
    let old = engine::is_old(install, hw, &s, run);
    // With the Classic rules the card's own defaults still go by the adapter the engine named. It checks the device
    // again.
    let adapter = around.adapter.as_ref().unwrap_or(hw);
    // Read before the display is chosen, so that an opt-out applies to both.
    let mut extra = read_switches(s.get("Extra"));
    if old {
        extra.remove("JAXE_LEGACY_GPU");
    }
    let polaris = [hw, adapter]
        .iter()
        .all(|card| card.generation == Gen::Polaris)
        && adapter.is_amd
        && !old;
    let overrides = ["JAXE_LEGACY_GPU", "JAXE_UPSCALER", "JAXE_NVIDIA_4GB"]
        .map(|key| (key, std::env::var(key).ok().filter(|v| !v.is_empty())));
    let legacy = super::legacy::legacy(
        super::legacy::Adapter {
            name: &adapter.gpu,
            amd: adapter.is_amd,
            memory: adapter.vram_gb,
            estimate: adapter.classic_vram_gb.unwrap_or(0) > 0,
            old,
            fixed_bench: run.is_bench() && s.is("Profile", "High end"),
            has_dlss: install.bin().join("dlss/nvngx_dlss.dll").is_file(),
        },
        |k| s.get(k),
        |k| {
            extra.get(k).or_else(|| {
                overrides
                    .iter()
                    .find(|(key, _)| *key == k)
                    .and_then(|(_, v)| v.as_deref())
            })
        },
    );
    let offline = super::anr::offline(old, s.on("Multiplayer"), run.is_bench(), |key| {
        extra.get(key)
    });
    let mut d = Draft {
        install,
        options: &ctx.options,
        around,
        hw,
        run,
        old,
        rx_package: engine::has_rx6000_package(install, hw, &s, run),
        low: profile::is_low_end(hw, &s),
        pro: s.is("Console", "PS5 Pro") && !old,
        rdna: !matches!(hw.generation, Gen::Polaris | Gen::Other) && !old,
        polaris,
        legacy,
        // The engine knows these two only as they are written here.
        polaris_auto: polaris
            && !s.on("GenericProfile")
            && s.is("Profile", "Auto")
            && !matches!(extra.get("JAXE_POLARIS_AUTO"), Some("0" | "off")),
        s,
        e: Pairs::default(),
        game: Pairs::default(),
        extra,
        console: String::new(),
        size: String::new(),
        rate: String::new(),
        upscaler: String::new(),
        quality: String::new(),
        taa: String::new(),
        frame_gen: String::new(),
        opti: None,
        amdnr: None,
        overlay: themes::overlay(ctx, settings),
        suited: Suited::default(),
    };
    let simulation = if d.s.is("FastSimulation", "Work batches") {
        "jobs"
    } else if d.s.is("FastSimulation", "Background updates") {
        "background"
    } else if d.s.is("FastSimulation", "Combined") {
        "1"
    } else {
        "0"
    };
    d.e.set("JAXE_FAST_SIM", simulation);
    d.detail();
    d.densities();
    d.apply_legacy();
    d.picture();
    if super::anr::count(&d.frame_gen).is_some()
        && !super::anr::use_generator(offline, |key| d.extra.contains(key))
    {
        d.frame_gen = "Off".into();
    }
    d.frame_generation();
    if anr.is_none() && super::anr::count(&d.frame_gen).is_none() {
        d.neural_suite();
    }
    d.game_lines();
    d.window_and_input();
    d.stability();
    d.engine_defaults();
    d.frame_warp();
    d.radeon_defaults();
    d.memory_and_threads();
    let (first_dred, capture_once) = d.diagnostics();
    d.frame_rates();
    d.shader_translation();
    let release = d.content_and_looks();
    d.engine_tests();
    if !d.old && !run.is_bench() {
        d.e.set(
            "JAXE_FOCUSED_FLARES",
            if d.s.is("LensEffects", "Focused") {
                "1"
            } else {
                "0"
            },
        );
    }
    if is_one_of(d.s.get("LensEffects"), &["Soft", "Custom"])
        && !run.is_bench()
        && engine::can_use_lens_effects(install, hw, &d.s, run)
    {
        super::policy::set_lens_effects(&d.s, &mut d.e);
    }
    d.keep_shaders();
    let (cpu_policy, cpu_trial, model_flags) = d.cpu();
    d.radeon_render(adapter);
    let nvidia_mesh_available = d.nvidia_mesh();
    d.drop_foreign_overrides(&model_flags);
    let lighting = d.lighting();
    d.apply_extra();
    // Read advice only after final overrides, including the selected adapter and frame cap.
    if custom != Some("dittosr")
        && !d.old
        && !run.is_bench()
        && d.e.text("JAXE_UPSCALER").eq_ignore_ascii_case("fsr")
        && d.e.text("JAXE_DRIVE_BENCH") != "1"
        && !d.e.contains("JAXE_UPSCALER_SCALE")
        && std::env::var_os("JAXE_UPSCALER_SCALE").is_none_or(|s| s.is_empty())
    {
        use super::adaptive;
        let option = |key: &str| {
            d.e.get(key)
                .map(str::to_owned)
                .or_else(|| std::env::var(key).ok())
        };
        if adaptive::enabled(option("JAXE_ADAPTIVE_FSR").as_deref()) {
            let cap =
                d.e.get("JAXE_FRAME_RATE")
                    .map(str::to_owned)
                    .or_else(|| {
                        std::env::var("JAXE_FRAME_RATE")
                            .ok()
                            .filter(|v| !v.is_empty())
                    })
                    .unwrap_or_else(|| {
                        if d.rate.eq_ignore_ascii_case("30 game, 60 shown") {
                            "30".into()
                        } else {
                            d.rate.clone()
                        }
                    });
            let mut target = option("JAXE_FSR_TARGET_FPS");
            if target.is_none()
                && let Some(value) = adaptive::target(&cap)
            {
                d.e.set("JAXE_FSR_TARGET_FPS", value);
                target = Some(value.to_owned());
            }
            let selection = if d.s.on("GenericProfile") {
                "Generic"
            } else {
                d.s.get("Profile")
            };
            let profile = [
                adapter.gpu.as_str(),
                adapter.driver.as_str(),
                selection,
                d.s.get("Console"),
                d.size.as_str(),
                d.quality.as_str(),
                d.rate.as_str(),
                settings.get("FsrVersion"),
                target.as_deref().unwrap_or_default(),
            ]
            .join("|");
            d.e.set("JAXE_FSR_LEARN_PROFILE", &profile);
            if let Some(scale) = adaptive::recommendation(&install.root, &profile, &d.quality) {
                d.e.set("JAXE_UPSCALER_SCALE", scale);
            }
        }
    }
    // Respect individual Advanced overrides and the diagnostic guard mode.
    if !d.old
        && d.s.is("MeshGuard", "Profile")
        && super::policy::reported_mesh(adapter)
        && d.e.text("JAXE_GUARD_MESH_INDIRECT") == "reported"
    {
        for (key, value) in [
            ("JAXE_MESH_GUARD_LITE", "1"),
            ("JAXE_MESH_BARRIER", "reported"),
            ("JAXE_CABLE_BARRIER", "full8"),
        ] {
            if !d.e.contains(key) {
                d.e.set(key, value);
            }
        }
    }
    let cmd = d.finish();

    d.e.remove("JAXE_SUPPORT_PACK");
    if !d.old && !run.is_bench() && !d.options.irradiance_limit {
        use super::hardware_support::{Resources, select};
        let layout = adapter.cpu_layout.as_ref();
        let card = Resources {
            threads: adapter.threads,
            detected_threads: layout.map_or(0, |l| l.threads),
            fast_cores: layout.map_or(0, |l| l.fast),
            dedicated_gb: if adapter.gpu.is_empty() || adapter.classic_vram_gb.unwrap_or(0) > 0 {
                0
            } else {
                adapter.vram_gb
            },
            ram_gb: adapter.ram_gb,
            apu_override: std::env::var_os("APU_WORKERS").is_some(),
            dsp_override: std::env::var_os("DSP_THREAD").is_some(),
        };
        let request = select(card, |key| d.s.get(key), |key| d.e.get(key));
        if !request.is_empty() {
            d.e.set("JAXE_SUPPORT_PACK", request);
        }
    }
    let mut plan = Plan {
        summary: d.summary(&lighting, &cpu_policy, menus),
        cmd,
        release,
        first_dred,
        capture_once,
        cpu_policy,
        flicker_engine: lighting.engine.to_owned(),
        nvidia_mesh_available,
        lighting_available: lighting.available,
        // Off on every card (it costs frames and video memory); Fixes > Lighting turns it on.
        lighting_default: false,
        lighting_conflicts: lighting.conflicts,
        ..Plan::default()
    };
    if let Some(mode) = anr {
        if offline
            && d.opti.is_none()
            && d.amdnr.is_none()
            && d.e.text("JAXE_UPSCALER").eq_ignore_ascii_case("fsr")
        {
            d.game.set("fsr_version", "3.1");
            d.e.set("JAXE_ANR", mode);
            plan.summary
                .push_str(&format!(", ANR {} requested", mode.to_ascii_uppercase()));
        } else {
            plan.summary += ", ANR skipped (launch mode or other backend)";
        }
    }
    if let Some(mode) = custom {
        let card = match hw.generation {
            Gen::Rdna2 => neural::provider::model(&hw.gpu, b'6'),
            Gen::Rdna3 => neural::provider::model(&hw.gpu, b'7'),
            _ => false,
        };
        let version = d.e.text("JAXE_FSR_VERSION");
        let allowed = !run.is_bench()
            && d.e.text("JAXE_DRIVE_BENCH") != "1"
            && !d.s.on("Multiplayer")
            && d.opti.is_none()
            && d.amdnr.is_none()
            && d.e.text("JAXE_NATIVE_NR").is_empty()
            && d.e.text("JAXE_UPSCALER").eq_ignore_ascii_case("fsr")
            && (mode != "noexcuse"
                || hw.is_amd
                    && card
                    && !d.s.on("AmdNrEnabled")
                    && version != "3"
                    && !version.starts_with("3.")
                    && d.e.text("JAXE_FSR_PATH").is_empty());
        if allowed {
            if mode == "dittosr" {
                d.game.set("fsr_version", "3.1");
            }
            d.opti = Some(Opti {
                mode: mode.into(),
                upscaler: "fsr".into(),
                count: neural::provider::quality(d.s.get("NoExcuseMode")),
                fsr31: false,
            });
            plan.summary
                .push_str(&format!(", {} requested", settings.get("Upscaler")));
        } else {
            plan.summary.push_str(&format!(
                ", {} skipped (hardware, launch mode or other backend)",
                settings.get("Upscaler")
            ));
        }
    }
    if crate::start::driver::enabled(&d.s) {
        plan.summary += ", RADV (Experimental)";
        let bin = install.bin();
        for (k, v) in [
            ("JAXE_SDL_PATH", bin.clone()),
            ("JAXE_SHADER_REPLACE", bin.join("shader-replace")),
            ("JAXE_MNK_BINDINGS", bin.join("bindings.ini")),
        ] {
            if d.e.text(k).is_empty() && (k != "JAXE_MNK_BINDINGS" || v.is_file()) {
                d.e.set(k, v.display());
            }
        }
    }
    if let Some(selected) = d.e.get("JAXE_SUPPORT_PACK") {
        plan.summary.push_str(&format!(
            ", Hardware support ({})",
            selected.replace(',', ", ")
        ));
    }
    if let Run::Bench { custom } = run {
        plan.bench = Some(d.bench(ctx, custom, cpu_trial));
        plan.summary += ", BENCHMARK RUN";
    }
    Plan {
        env: d.e,
        game: d.game,
        opti: d.opti,
        amdnr: d.amdnr,
        suited: d.suited,
        ..plan
    }
    .with_frame_gen_key()
}

/// What came of the lighting fix.
pub(super) struct Lighting {
    pub wanted: bool,
    available: bool,
    pub conflicts: Vec<String>,
    /// `$flickerEngine`.
    engine: &'static str,
}

/// The names of Advanced switches: `JAXE_` and two short ones of older versions.
fn switch() -> &'static Regex {
    static SWITCH: OnceLock<Regex> = OnceLock::new();
    SWITCH.get_or_init(|| {
        Regex::new(r"(?i)^(JAXE_\w+|APU_WORKERS|DSP_THREAD)=(.*)$").expect("a valid pattern")
    })
}

/// Advanced switches: `KEY=value` pairs separated by `;`. Values may contain spaces.
pub(super) fn read_switches(text: &str) -> Pairs {
    let mut switches = Pairs::default();
    for entry in text.split(';') {
        if let Some(found) = switch().captures(entry.trim()) {
            let name = found[1].to_uppercase();
            let value = found[2].trim();
            if name.starts_with("JAXE_") {
                switches.set(&name, value);
            } else {
                switches.set(&format!("JAXE_{name}"), value);
            }
        }
    }
    switches
}

impl Draft<'_> {
    pub fn is(&self, name: &str, value: &str) -> bool {
        self.e.text(name).eq_ignore_ascii_case(value)
    }

    /// The RX 6000 shader set owns its variants: the lighting fix must not replace them.
    fn keep_shaders(&mut self) {
        let name = "JAXE_SHADER_REPLACE";
        if let Some(own) = self.e.get(name)
            && !self.extra.contains(name)
        {
            self.extra.set(name, own);
        }
    }

    /// Resolved afresh for each launch, also for previews and shader preparation. An explicit 1 bypasses the verdict of
    /// a benchmark, never the hardware checks. Returns what to call it, the trial, and the switches of the profile.
    fn cpu(&mut self) -> (String, Option<CpuTrial>, Pairs) {
        let plan = if self.old || self.options.irradiance_limit {
            None
        } else {
            cpu::worker_plan(self.hw)
        };
        let Some(plan) = plan else {
            return ("standard".to_owned(), None, Pairs::default());
        };
        let extra = &self.extra;
        let (on, trial) = match extra.get("JAXE_CPU_BALANCED") {
            Some(own) => (own == "1", None),
            None => cpu::balance(self.install, self.hw, &self.s, self.run, &plan),
        };
        let mut state = "off";
        if on {
            state = "overridden";
            let workers = extra.text("JAXE_SUBRENDER_WORKERS");
            for (name, value) in plan.flags.iter() {
                let overridden = extra.contains(name)
                    || match name {
                        "JAXE_SUBRENDER_ORDER" => !workers.is_empty() && workers != "5",
                        "JAXE_SUBMIT_AHEAD_PRIORITY" if extra.text("JAXE_SUBMIT_AHEAD") == "0" => {
                            true
                        }
                        "JAXE_HELPER_PRIORITY" | "JAXE_SUBMIT_AHEAD_PRIORITY" => {
                            extra.contains("JAXE_RECORD_PRIORITY")
                        }
                        "JAXE_PRELOAD_THREADS" => {
                            self.e.contains(name) || extra.contains("JAXE_PRELOAD_CPU")
                        }
                        _ => false,
                    };
                if !overridden {
                    self.e.set(name, value);
                    state = "on";
                }
            }
            if state == "on" {
                self.e.set("JAXE_CPU_BALANCED", 1);
            }
        }
        (format!("{} {state}", plan.profile), trial, plan.flags)
    }

    /// Adaptive shading (`RX6000_RENDER_AUTO`) apart from ray tracing and uploads.
    fn radeon_render(&mut self, adapter: &Hardware) {
        static SERIES: OnceLock<Regex> = OnceLock::new();
        let name = SERIES.get_or_init(|| {
            Regex::new(r"(?i)\bRX\s*([67])[0-9]{3}(?:M|S|XT|XTX|MXT|GRE)?\b")
                .expect("a valid pattern")
        });
        if self.old || self.options.irradiance_limit || self.options.rx6700_test || !adapter.is_amd
        {
            return;
        }
        let Some(found) = name.captures(&adapter.gpu) else {
            return;
        };
        let picked = series_profile(adapter, &self.s);
        let own = picked.eq_ignore_ascii_case(series(adapter));
        let marker = match (&found[1], adapter.generation) {
            ("6", Gen::Rdna2) if own => "JAXE_RX6000_RENDER_AUTO",
            ("7", Gen::Rdna3) if own => "JAXE_RX7000_AUTO",
            _ => return,
        };
        if is_one_of(self.extra.text(marker), &["0", "off"]) {
            return;
        }
        self.e.set(marker, 1);
        if marker == "JAXE_RX6000_RENDER_AUTO" && self.is("JAXE_RX6000_LIVE_LANES", "1") {
            self.e.set("JAXE_RX6000_GATHER_OPT", 1);
        }
        self.e.set("JAXE_RT_PACKED_INDICES", 1);
        self.e.set("JAXE_RT_EXACT_PACKED_REUSE", 1);
        if !self.s.is("UploadMode", "Off") {
            self.e.set("JAXE_STAGED_UPLOAD_BATCH", 1);
        }
    }

    /// The mesh guard is the default only for playing on NVIDIA with the current engine, which checks the actual
    /// adapter even if the launcher's reading was stale. Before saved overrides, without pinning it to the profile.
    fn nvidia_mesh(&mut self) -> bool {
        let gpu = self.hw.gpu.to_ascii_uppercase();
        let available = !self.hw.is_amd
            && (gpu.contains("NVIDIA") || gpu.contains("GEFORCE"))
            && series_profile(self.hw, &self.s).eq_ignore_ascii_case("Other")
            && !self.old
            && !self.options.irradiance_limit
            && !self.run.is_bench()
            && self.extra.text("JAXE_STRICT_SHADERS") != "1"
            && self.extra.text("JAXE_DRIVE_BENCH") != "1";
        if available {
            self.e.set("JAXE_NVIDIA_MESH_GUARD", 1);
        } else {
            self.extra.remove("JAXE_NVIDIA_MESH_GUARD");
        }
        available
    }

    /// A saved override copied from another PC must never enable a model's own switch on unrelated hardware, even when
    /// the profile was forced on.
    fn drop_foreign_overrides(&mut self, model: &Pairs) {
        for name in [
            "JAXE_HELPER_PRIORITY",
            "JAXE_SUBMIT_AHEAD_PRIORITY",
            "JAXE_SUBRENDER_ORDER",
        ] {
            if !model.contains(name) {
                self.extra.remove(name);
            }
        }
        let clamp = "JAXE_TITLE_PRIO_CLAMP";
        if self.extra.text(clamp).eq_ignore_ascii_case("normal") && !model.contains(clamp) {
            self.extra.remove(clamp);
        }
        // The launcher's own: only an applied plan is marked.
        self.extra.remove("JAXE_CPU_BALANCED");
    }

    /// The Radeon lighting fix. Only the RX 9000 on the current engine has gameplay evidence. A custom shader folder
    /// owns its own variants, and the RX 6000 package is never reinterpreted.
    fn lighting(&mut self) -> Lighting {
        let current = self.hw.is_amd && !self.old && !self.options.irradiance_limit;
        let shaders = self.extra.get("JAXE_SHADER_REPLACE");
        let available = current && shaders.is_none();
        // RX 6000 on Auto uses the current engine with its own bundled shaders. That supports shadow settings, even
        // though the lighting fix is unavailable.
        let own_package = shaders.is_some_and(|dir| {
            self.rx_package && dir.eq_ignore_ascii_case(&text(&self.rx6000_shaders()))
        });
        let engine = match (available, current && own_package) {
            (true, _) => "newest",
            (false, true) => "newest-rx6000",
            _ => "",
        };
        let wanted = self.extra.remove("JAXE_RADEON_LIGHTING").as_deref() == Some("1");
        let mut conflicts = Vec::new();
        if wanted && available {
            conflicts = set_radeon_lighting(&mut self.e, &mut self.extra);
            self.e.set("JAXE_RADEON_LIGHTING", 1);
            // Direct uploads do not select lighting shaders. Smaller cards stay on their existing path. Copies stay on
            // the copy queue: forcing them onto the graphics queue tripled the jitter between frames on an RX 9070 XT.
            if matches!(self.hw.generation, Gen::Rdna3 | Gen::Rdna4)
                && self.hw.vram_gb >= 16
                && !self.s.is("DirectObjects", "Off")
                && !self.s.is("UploadMode", "Off")
            {
                self.e.set("JAXE_OBJECT_DIRECT", 1);
            }
            // Leaves out four long records per frame unless logging was asked for.
            if !self.around.rust_log && self.e.text("JAXE_LOG").is_empty() {
                self.e
                    .set("JAXE_LOG", "info,jaxe_gpu::lighting_probe::budget=warn");
            }
        }
        Lighting {
            wanted,
            available,
            conflicts,
            engine,
        }
    }

    fn apply_extra(&mut self) {
        if self.s.is("ShadowDistance", "low") {
            self.e.set("JAXE_SHADOW_DISTANCE", "low");
        }
        let cascades = self.s.get("ShadowCascades");
        if ["1", "2", "3"].contains(&cascades) {
            self.e.set("JAXE_SHADOW_CASCADES", cascades);
        }
        // Another card must not get it from Advanced switches copied from another PC.
        if self.polaris {
            self.e.set("JAXE_POLARIS_AUTO", 1);
        } else {
            self.extra.remove("JAXE_POLARIS_AUTO");
        }
        // A worker count explicitly set by the user stays manual, even when it equals Auto.
        self.extra.remove("JAXE_DSTORAGE_AUTO_WORKERS");
        if !self.old
            && !self.extra.contains("JAXE_DSTORAGE_WORKERS")
            && let Some(n) = self.e.get("JAXE_DSTORAGE_WORKERS").map(str::to_owned)
        {
            self.e.set("JAXE_DSTORAGE_AUTO_WORKERS", n);
        }
        for (name, value) in self.extra.iter() {
            self.e.set(name, value);
        }
        if self.is("JAXE_IRRADIANCE_GUARD", "1") {
            self.e.set("JAXE_ASYNC_COMPUTE", 0);
        }
        // Larger RDNA systems otherwise default to a recording mode that does not submit the title's compute lists. A
        // worker count set by hand stays.
        if self.rdna
            && self.hw.threads > 16
            && self.is("JAXE_ASYNC_COMPUTE", "1")
            && !self.e.contains("JAXE_SUBRENDER_WORKERS")
        {
            self.e.set("JAXE_SUBRENDER_WORKERS", 5);
        }
    }

    /// What depends on the environment with everything in it. Returns the engine's arguments.
    fn finish(&mut self) -> Vec<String> {
        // Shader preparation has no title. It gets the reflection variant that Play picks after the last F10 settings.
        self.e.remove("JAXE_FULL_SIZE_REFLECTIONS");
        if !self.old
            && !self.options.irradiance_limit
            && self.game.text("full_size_reflections") == "on"
        {
            self.e.set("JAXE_FULL_SIZE_REFLECTIONS", 1);
        }
        // The engine only looks whether it is there. A literal "0" would turn DRED on, so an explicit opt-out becomes
        // an absent switch.
        let dred = self.e.get("JAXE_D3D12_DRED");
        if dred.is_some_and(|own| is_one_of(own, &["0", "off", "false", "no", ""])) {
            self.e.remove("JAXE_D3D12_DRED");
        }
        // The game's documented value for a comparison of lighting over time.
        if self.is("JAXE_LIGHTING_TAA", "1") {
            self.game.set("taa", 1);
        }
        self.e.remove("JAXE_COOP");
        let series_s = self.console.eq_ignore_ascii_case("Series S");
        let console = match (self.pro, series_s) {
            (true, _) => "ps5-pro",
            (_, true) => "series-s",
            _ => "series-x",
        };
        let mut cmd = vec!["--console".to_owned(), console.to_owned()];
        // Sessions without ray tracing can spare separate render targets.
        if self.hw.is_amd && !self.extra.contains("JAXE_ALIAS_SHARE") && self.is("JAXE_RT", "off") {
            self.e.set("JAXE_ALIAS_SHARE", 0);
        }
        set_stream(self.hw, &self.s, series_s, &mut self.e, self.old);
        // The low profile's fixed drop hides the recovery by distance. Below 6 GB the careful starting detail stays, and
        // so do picks of the player's own.
        let managed = !is_one_of(
            self.e.text("JAXE_MEMORY_AUTO").trim(),
            &["0", "off", "false"],
        );
        if !self.old
            && self.low
            && self.hw.vram_gb >= 6
            && managed
            && self.s.is("D_texture_detail", "Profile")
        {
            self.game.set("texture_detail", "full");
        }
        // Explicit sizes replace the automatic pool: "1650", "1650 MB". "Game's own" and Auto pass none.
        let budget = self.s.get("StreamBudget");
        let tiny_pool = self.legacy.tiny
            && managed
            && self.s.is("StreamBudget", "Auto")
            && ["JAXE_STREAM_AUTO", "JAXE_STREAM_FLOOR_MB"]
                .iter()
                .all(|k| !self.e.contains(k) && std::env::var_os(k).is_none());
        let amount = if tiny_pool {
            if !self.e.contains("JAXE_STREAM_KEEP_TOTAL")
                && std::env::var_os("JAXE_STREAM_KEEP_TOTAL").is_none()
            {
                self.e.set("JAXE_STREAM_KEEP_TOTAL", 1);
            }
            Some("2000")
        } else if is_number(budget) {
            Some(budget)
        } else {
            budget
                .find(|c: char| !c.is_ascii_digit())
                .filter(|at| *at > 0 && starts_with(&budget[*at..], " MB"))
                .map(|at| &budget[..at])
        };
        if let Some(amount) = amount
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| *n > 0)
        {
            cmd.extend(["--stream-budget".to_owned(), amount.to_string()]);
        }
        // For testing: the game runs as if the card's budget were that.
        let card = self.e.text("JAXE_CARD_BUDGET_MB");
        if is_number(card) {
            cmd.extend(["--card-budget".to_owned(), card.to_owned()]);
        }
        self.show_profile();
        cmd
    }

    /// F1 shows the card picked, also a manual *Other*. A Polaris card on *Auto* is named there without a change to
    /// the choice and without any fix turned on.
    fn show_profile(&mut self) {
        let legacy = !self.s.on("GenericProfile")
            && self.s.is("Profile", "Auto")
            && self.hw.is_amd
            && detect::generation(&self.hw.gpu) == Gen::Polaris;
        let shown = if legacy {
            "Legacy"
        } else {
            series_profile(self.hw, &self.s)
        };
        self.e.set("JAXE_GPU_PROFILE_SHOWN", shown);
    }

    fn bench(&mut self, ctx: &Ctx, custom: bool, trial: Option<CpuTrial>) -> BenchRun {
        let root = &self.install.root;
        let dir = self
            .install
            .logs()
            .join(format!("bench-{}", files::stamp()));
        let mut custom = custom;
        // After Extra: a scored lap must never load the player's DLLs.
        if !custom {
            self.e.set("JAXE_NO_MODS", 1);
        }
        // As the detached camera, whatever Play's lens and Extra settings are.
        if self.e.text("JAXE_DRIVE_CAMERA") != "0" {
            self.e.set("JAXE_DOF", "off");
        }
        self.e.set("JAXE_DRIVE_BENCH", 1);
        self.e.set("JAXE_DRIVE_LAPS", 1);
        self.e.set("JAXE_PERF_LOG", 1);
        let title = title::current(self.install, &self.s).map(|(_, title)| title.id);
        if let Some(id) = title.filter(|id| !id.is_empty()) {
            let history = saves::data_root(ctx).join(id).join("history");
            self.e.set("JAXE_HISTORY_DIR", text(&history));
            if history.join("next-route.txt").exists() {
                self.e.set("JAXE_REPLAY_SCENE", 1);
                custom = true;
            }
        }
        // The card's time by program, for profiling. Costs about 5 frames a second.
        if root.join("bench").join("card-times").exists() {
            self.e.set("JAXE_CARD_TIMES", 1);
        }
        self.e.set("JAXE_DRIVE_DIR", text(&dir));
        self.e.set("JAXE_DRIVE_DONE", text(&dir.join("done.txt")));
        // Always apart from the player's data. The start puts a checked copy of the benchmark's save there.
        let data = root.join("bench-data").join(super::new_id());
        self.e.set("JAXE_DATA_DIR", text(&data));
        BenchRun {
            dir,
            custom,
            trial: trial.filter(|_| !custom),
        }
    }
}

/// `^\d+$`.
pub(super) fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn starts_with(value: &str, start: &str) -> bool {
    value
        .get(..start.len())
        .is_some_and(|own| own.eq_ignore_ascii_case(start))
}

pub(super) fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl Plan {
    fn with_frame_gen_key(mut self) -> Self {
        links::set_frame_gen_key(&mut self);
        self
    }
}
