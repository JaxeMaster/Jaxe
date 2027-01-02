//! The steps of a plan about the picture: detail, sizes, the upscaler and frame generation.

use crate::hardware::{Gen, Screen};
use crate::pairs::Pairs;

use super::plan::{Draft, starts_with, text};
use super::policy::{LOW_GLOBAL_ILLUMINATION, is_one_of, set_reflections};
use super::profile::{display, generation};
use super::{Opti, Suited, links};

/// `$GameKeys`: the settings of the game the launcher writes. The second half are F10's Untested ones, always the
/// stock value the title sets for the console picked.
pub(super) const GAME_KEYS: [&str; 34] = [
    "texture_detail",
    "lod_scale",
    "grass_lod",
    "small_cull_threshold",
    "volumetrics_quality",
    "directional_shadow_quality",
    "reflection_quality",
    "full_size_reflections",
    "particle_quality",
    "hair_gpu_memory_budget",
    "texture_streaming_quality",
    "rt_directional_shadows",
    "rt_local_shadows",
    "rt_lod_light_shadows",
    "rt_dynamic_shadows",
    "bvh_quality",
    "global_illumination_quality",
    "motion_blur",
    "upscaler_sharpening",
    "taa",
    "local_shadow_quality",
    "tex_lod_scale_global",
    "ambient_lighting_quality",
    "anisotropic_filtering",
    "hair_quality",
    "terrain_quality",
    "terrain_shadow_quality",
    "water_reflection_quality",
    "water_refraction_quality",
    "particle_lighting_quality",
    "scattering_volume_quality",
    "sharpen_enabled",
    "fsr_sharpen",
    "fsr_quality",
];

/// `$HighGame`: the console's detail with draw distance; sun shadows, local shadows and reflections at medium, and
/// sharper textures far away.
const HIGH: [(&str, &str); 4] = [
    ("directional_shadow_quality", "medium"),
    ("local_shadow_quality", "medium"),
    ("reflection_quality", "medium"),
    ("tex_lod_scale_global", "1.5"),
];

/// `$LowGame`: Series X a few steps down, video memory kept under 8 GB. Bounce lighting flickered at low.
const LOW: [(&str, &str); 10] = [
    ("texture_detail", "1 level down"),
    ("lod_scale", "0.75"),
    ("grass_lod", "0.5"),
    ("volumetrics_quality", "medium"),
    ("directional_shadow_quality", "medium"),
    ("reflection_quality", "medium"),
    ("hair_gpu_memory_budget", "low"),
    ("texture_streaming_quality", "low"),
    ("global_illumination_quality", LOW_GLOBAL_ILLUMINATION),
    ("local_shadow_quality", "medium"),
];

const NATIVE_TAA: &str = "Native TAA (no upscaler)";

impl Draft<'_> {
    /// The profile's detail, then the picks of the Detail page.
    pub fn detail(&mut self) {
        // The PS5 Pro's preset owns the detail, but small cards keep the lighter tier's texture and hair budgets.
        const OWN: [&str; 3] = [
            "texture_detail",
            "texture_streaming_quality",
            "hair_gpu_memory_budget",
        ];
        let detail: &[(&str, &str)] = if self.low { &LOW } else { &HIGH };
        for key in GAME_KEYS {
            let value = detail
                .iter()
                .find(|(own, _)| *own == key && (!self.pro || OWN.contains(&key)));
            self.game.set(key, value.map_or("default", |(_, v)| v));
        }
        // The engine applies both only with full size reflections and global illumination on High.
        self.game.set("full_size_glass", "off");
        self.game.set("full_size_water", "off");
        self.game.set("screen_lighting", "off");
        self.game.set("lens_flare_intensity", "1.0");
        if !self.pro {
            self.game.set("motion_blur", "off");
        }
        self.game.set("upscaler_sharpening", "1");
        // Players' fix for flickering shadows on these cards, and less work for them.
        if !self.pro && self.is_rdna2_or_3() {
            self.game.set("directional_shadow_quality", "medium");
        }
        for (key, value) in self.s.iter() {
            if let Some(name) = key.strip_prefix("D_")
                && !value.is_empty()
                && !value.eq_ignore_ascii_case("Profile")
            {
                self.game.set(name, without_star(value));
            }
        }
        set_reflections(&mut self.game, &self.s, self.low && !self.pro);
    }

    pub fn is_rdna2_or_3(&self) -> bool {
        matches!(self.hw.generation, Gen::Rdna2 | Gen::Rdna3 | Gen::Rdna35)
    }

    /// Draw distance scales the detail distance picked before; crowds and traffic thin the title's own.
    pub fn densities(&mut self) {
        let distance = percent(self.s.get("DrawDistance"));
        if distance != 100 {
            let own = self.game.text("lod_scale");
            let base = if own.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                own.parse().unwrap_or(1.0)
            } else {
                1.0
            };
            // The title takes only these: the nearest one at or under the scaled distance.
            let want: f64 = base * f64::from(distance) / 100.0;
            let steps = [4.0, 2.0, 1.5, 1.0, 0.75, 0.5, 0.25];
            let step = steps.into_iter().find(|step| *step <= want + 0.001);
            self.game.set("lod_scale", step.unwrap_or(0.25));
        }
        for (key, name) in [
            ("CrowdDensity", "JAXE_CROWD_DENSITY"),
            ("TrafficDensity", "JAXE_TRAFFIC_DENSITY"),
        ] {
            let share = percent(self.s.get(key));
            if share != 100 {
                self.e.set(name, share);
            }
        }
    }

    pub fn apply_legacy(&mut self) {
        if let Some(mode) = self.legacy.mode {
            self.e.set("JAXE_LEGACY_GPU", mode);
        }
        if !self.legacy.four_gb {
            return;
        }
        if std::env::var_os("JAXE_COMPACT_HEAPS").is_none() {
            self.e.set("JAXE_COMPACT_HEAPS", 1);
        }
        for (k, v) in [
            ("texture_detail", "2 levels down"),
            ("volumetrics_quality", "low"),
            ("directional_shadow_quality", "low"),
        ] {
            if self.s.is(&format!("D_{k}"), "Profile") {
                self.game.set(k, v);
            }
        }
        if !self.legacy.tiny {
            return;
        }
        for (k, v) in [
            ("local_shadow_quality", "low"),
            ("grass_lod", "0.25"),
            ("small_cull_threshold", "4"),
            ("reflection_quality", "low"),
            ("particle_quality", "low"),
            ("rt_directional_shadows", "low"),
            ("rt_dynamic_shadows", "off"),
            ("lod_scale", "0.5"),
        ] {
            if k == "lod_scale" && percent(self.s.get("DrawDistance")) != 100 {
                continue;
            }
            let key = format!("D_{k}");
            if self.s.get(&key).is_empty() || self.s.is(&key, "Profile") {
                self.game.set(k, v);
            }
        }
        self.e.set("JAXE_NVIDIA_4GB", 1);
        if is_one_of(
            self.game.text("screen_lighting"),
            &["low", "medium", "high"],
        ) {
            self.e.set("JAXE_AMBIENT", 0);
        }
        for (k, v) in [
            ("JAXE_RT", "off"),
            ("JAXE_AMBIENT", "1"),
            ("JAXE_REFLEX_SLEEP", "0"),
            ("JAXE_SOLID_CABLES", "1"),
            ("JAXE_D3D12_BACKGROUND", "0"),
            ("JAXE_D3D_BG_IDLE", "1"),
            ("JAXE_DLSS_PRESET", "K"),
            ("JAXE_SHADOW_DISTANCE", "low"),
        ] {
            if !self.e.contains(k) && std::env::var_os(k).is_none() {
                self.e.set(k, v);
            }
        }
    }

    /// The console, the frame rate, the output size, the upscaler and TAA. What F10 can change too goes to the game's
    /// settings file and not into switches.
    pub fn picture(&mut self) {
        let profile = |value: &str, other: &str| {
            if value.eq_ignore_ascii_case("Profile") {
                other.to_owned()
            } else {
                value.to_owned()
            }
        };
        let s = &self.s;
        let lighter = self.polaris_auto || self.legacy.display;
        let suited = if lighter { "Series S" } else { "Series X" };
        let console = profile(s.get("Console"), suited);
        let console = without_star(&console);
        // Ultra PC runs the game's native Series X mode.
        let series_x = console.eq_ignore_ascii_case("Ultra PC")
            || (self.old && console.eq_ignore_ascii_case("PS5 Pro"));
        self.console = if series_x { "Series X" } else { console }.to_owned();

        let suits = display(self.hw, s, self.around.screen, lighter);
        let cap = if self.legacy.tiny { "30" } else { suits.cap };
        let up = if self.legacy.dlss { "DLSS" } else { "FSR" };
        self.rate = profile(s.get("FrameRate"), cap);
        self.size = profile(s.get("Resolution"), suits.resolution);
        if s.is("Resolution", "Monitor") {
            suits.monitor.clone_into(&mut self.size);
        }
        self.quality = profile(s.get("UpscaleQuality"), suits.quality);
        self.upscaler = profile(s.get("Upscaler"), up);
        self.suited = Suited {
            console: suited,
            resolution: suits.resolution,
            quality: suits.quality,
            upscaler: up,
            rate: cap,
            runs: self.console.clone(),
        };

        // 30 game, 60 shown: the game runs at its own 30, its clock steps in 1/30 s, and frame generation shows 60.
        // XeSS's, because FSR's generated frames came out uneven.
        let half = self.rate.eq_ignore_ascii_case("30 game, 60 shown");
        let rate = if self.rate.eq_ignore_ascii_case("Uncapped") {
            "0"
        } else if half {
            "30"
        } else {
            &self.rate
        };
        self.game.set("frame_rate", rate);
        self.frame_gen = if half && s.is("FrameGen", "Off") {
            "XeSS 2x".to_owned()
        } else {
            s.get("FrameGen").to_owned()
        };
        // Older versions saved a matching plain pick for one of the neural page. Native picks save Off there.
        if s.on("AmdNrEnabled")
            && !self.run.is_bench()
            && let Some(count @ (3 | 4)) = links::digit(&self.frame_gen, "XeSS ", "x")
            && s.is("AmdNrFgMode", &format!("XeFG {count}x"))
        {
            self.frame_gen = links::plain_frame_gen(s.get("AmdNrFgMode"));
        }

        self.output_size();
        self.anti_aliasing();
    }

    /// The size and the ultrawide size are shared with F10. The engine patches the game for an ultrawide size itself.
    fn output_size(&mut self) {
        let wide = links::linked(links::ULTRAWIDE, &self.size)
            .filter(|size| *size != "off")
            .map_or(self.s.get("Ultrawide"), |_| &self.size)
            .to_owned();
        let size = ultrawide_size(&wide, self.around.screen).map(str::to_owned);
        let fov = links::linked(links::FOV, self.s.get("CameraFov"));
        self.game.set("fov_scale", fov.unwrap_or("default"));
        // Auto uses the selected resolution as a height limit. Off, or Auto on a 16:9 monitor, says so over the file's
        // line.
        self.game.set("ultrawide", links::game_ultrawide(&wide));
        let resolution = match size.as_deref() {
            None | Some("auto") => links::game_resolution(&self.size),
            Some(_) => "default",
        };
        self.game.set("resolution", resolution);
        if let Some(size) = size {
            let options = self.install.root.join("ultrawide").join("uw-options.ini");
            self.e.set("JAXE_ULTRAWIDE", &size);
            self.e.set("JAXE_ULTRAWIDE_OPTIONS", text(&options));
            self.size = format!("{size} ultrawide");
        } else {
            self.e.set("JAXE_ULTRAWIDE", "off");
        }
    }

    fn anti_aliasing(&mut self) {
        let taa = self.s.get("Taa");
        self.taa = if taa.is_empty() { "Default" } else { taa }.to_owned();
        let no_frame_gen = self.generates("Off");
        // Both run at native size without an upscaler, unless frame generation needs its inputs. With the upscaler on
        // and TAA off the picture was black or blurry: upscalers need jittered frames.
        if is_one_of(&self.taa, &[NATIVE_TAA, "Off"]) && no_frame_gen {
            "Off".clone_into(&mut self.upscaler);
        }
        // Game or Off: none of ours.
        let ours = is_one_of(&self.upscaler, &["FSR", "XeSS", "DLSS"]);
        let upscaler = self.upscaler.to_lowercase();
        self.e
            .set("JAXE_UPSCALER", if ours { &upscaler } else { "off" });
        // Off: the game renders at the full output size. Anything else puts the game's own back.
        let native = self.upscaler.eq_ignore_ascii_case("Off");
        self.game
            .set("scaling_mode", if native { "1/1" } else { "default" });
        let taa = match self.taa.to_ascii_lowercase().as_str() {
            "native taa (no upscaler)" | "on (taa 1)" => "1",
            "on (taa 2)" => "2",
            "off" if no_frame_gen => "0",
            _ => "default",
        };
        self.game.set("taa", taa);
    }

    /// Whether the pick on the frame generation page is this one.
    pub fn generates(&self, pick: &str) -> bool {
        self.frame_gen.eq_ignore_ascii_case(pick)
    }

    pub fn frame_generation(&mut self) {
        if !self.generates("Off") {
            self.need_upscaler();
        }
        // XeSS frame generation takes the frame's inputs only while the game's own is off: a line left in its settings
        // file kept XeSS waiting.
        if self.generates("Off") || starts_with(&self.frame_gen, "XeSS") {
            self.game.set("frame_generation", "off");
        }
        let fsr31 = self.has_fsr31();
        let upscaler = self.e.text("JAXE_UPSCALER").to_owned();
        let pick = self.frame_gen.clone();
        if self.generates("FSR 2x") {
            self.fsr_frame_generation();
        } else if let Some(count) = super::anr::count(&pick) {
            self.generate(count, "anr");
        } else if let Some(count) = links::digit(&pick, "XeSS ", "x (OptiScaler)") {
            // jaxe's own XeSS with OptiScaler's behind it for the count.
            self.e.set("JAXE_XESS_FG", count);
            self.e.set("JAXE_XESS_FG_UNCAPPED", 1);
            self.opti = Some(Opti {
                mode: "xefg".to_owned(),
                count,
                upscaler,
                fsr31,
            });
        } else if let Some(count @ (5 | 6)) = links::digit(&pick, "XeSS ", "x (AMD-NR)")
            && !self.run.is_bench()
        {
            self.e.set("JAXE_XESS_FG", count);
            self.e.set("JAXE_XESS_FG_UNCAPPED", 1);
            // The suite, only for its frame generation.
            self.amdnr = Some(Pairs::from_iter([("FgMode", format!("XeFG {count}x"))]));
        } else if let Some(count) = links::digit(&pick, "ANR ", "x (OptiScaler)") {
            self.generate(count, "dlss");
            // Through OptiScaler's stand-in Reflex held every frame for about 200 ms.
            self.e.set("JAXE_REFLEX", "off");
            self.e.set("JAXE_FG_LABEL", "ANR");
            self.opti = Some(Opti {
                mode: "anr".to_owned(),
                count,
                upscaler,
                fsr31,
            });
        } else if let Some(count) = links::digit(&pick, "XeSS ", "x") {
            self.e.set("JAXE_XESS_FG", count);
        }
    }

    /// One of the engine's own generators, for the engine and in the game's file.
    fn generate(&mut self, count: u32, generator: &str) {
        self.e.set("JAXE_FRAME_GENERATION", format!("{count}x"));
        self.e.set("JAXE_FRAME_GENERATOR", generator);
        self.game.set("frame_generation", format!("{count}x"));
        self.game.set("frame_generator", generator);
    }

    /// Frame generation takes its inputs from an upscaler of ours: FSR unless one is picked, at native size when
    /// upscaling is off.
    fn need_upscaler(&mut self) {
        if is_one_of(self.e.text("JAXE_UPSCALER"), &["fsr", "xess"]) {
            return;
        }
        if self.upscaler.eq_ignore_ascii_case("Off") {
            "Native".clone_into(&mut self.quality);
        }
        self.e.set("JAXE_UPSCALER", "fsr");
        "FSR".clone_into(&mut self.upscaler);
    }

    fn fsr_frame_generation(&mut self) {
        self.generate(2, "fsr");
        // FSR 4's runs on RX 9000 only, though the driver may still offer it to others.
        if self.hw.generation != Gen::Rdna4 {
            self.e.set("JAXE_FSR_FG_VERSION", "3.1");
        }
    }

    fn has_fsr31(&self) -> bool {
        starts_with(self.s.get("FsrVersion"), "3.1") && self.hw.generation == Gen::Rdna4
    }

    /// The AMD-NR suite of the Neural page. Never in a benchmark.
    pub fn neural_suite(&mut self) {
        let anr = self.opti.as_ref().is_some_and(|opti| opti.mode == "anr");
        let on = self.s.on("AmdNrEnabled");
        if anr || self.run.is_bench() || !(on || self.amdnr.is_some()) {
            return;
        }
        let mut mode = match &self.amdnr {
            Some(suite) => suite.text("FgMode").to_owned(),
            None => self.s.get("AmdNrFgMode").to_owned(),
        };
        // It takes the place of OptiScaler, with its request for frame generation.
        if let Some(opti) = self.opti.take() {
            mode = format!("XeFG {}x", opti.count);
        }
        // A plain pick on the frame generation page runs jaxe's own generator, never the suite's.
        let plain = matches!(links::digit(&self.frame_gen, "XeSS ", "x"), Some(2..=4));
        if plain || self.generates("FSR 2x") {
            "Off".clone_into(&mut mode);
        }
        let mut count = 0;
        if let Some(own) = links::digit(&mode, "XeFG ", "x") {
            count = own;
            self.e.set("JAXE_XESS_FG", count);
            self.e.set("JAXE_XESS_FG_UNCAPPED", 1);
            self.e.remove("JAXE_FRAME_GENERATION");
            self.e.remove("JAXE_FRAME_GENERATOR");
            self.game.set("frame_generation", "off");
            self.frame_gen = format!("XeSS {count}x (AMD-NR)");
        } else if mode.eq_ignore_ascii_case("FSR-FG 2x") {
            count = 2;
            self.e.remove("JAXE_XESS_FG");
            self.e.remove("JAXE_XESS_FG_UNCAPPED");
            self.fsr_frame_generation();
            "FSR 2x".clone_into(&mut self.frame_gen);
        }
        // 5x and 6x can load the suite just for frame generation. A runtime saved while the suite was on stays unused.
        let runtime = match self.s.get("AmdNrRuntime") {
            own if on && !own.is_empty() => own,
            _ => "Off",
        }
        .to_owned();
        let off = |key: &str| self.s.is(key, "Off");
        let active = count > 0
            || !runtime.eq_ignore_ascii_case("Off")
            || !(off("AmdNrRtgi") && off("AmdNrGi") && off("AmdNrLook"))
            || !self.s.is("AmdNrFsr4Fast", "Off (Stock)");
        if active {
            self.need_upscaler();
        }
        self.amdnr = Some(self.suite(&mode, count, &runtime));
    }

    fn suite(&self, mode: &str, count: u32, runtime: &str) -> Pairs {
        let own = [
            "Proxy",
            "MenuKey",
            "Spoofing",
            "FgMode",
            "Count",
            "DynamicMfg",
            "MfgTargetFps",
            "FgPacing",
            "RayRegen",
            "RrPreRdna4",
            "RrPathTraced",
            "RrSkinSmooth",
            "RrStability",
            "Runtime",
            "Style",
            "Placement",
            "Passes",
            "WorkingScale",
            "FinalImage",
            "Intensity",
            "Temporal",
            "SkinProtect",
            "SkinIndep",
            "HaloGuard",
            "Interleave",
            "ChainedHist",
            "FastMode",
            "DynamicRes",
            "Fsr4Fast",
            "Rtgi",
            "Gi",
            "Look",
            "NeuralLight",
            "OtterRR",
        ];
        let mut suite: Pairs = own
            .iter()
            .map(|name| (*name, self.s.get(&format!("AmdNr{name}"))))
            .collect();
        suite.set("FgMode", mode);
        suite.set("Count", count);
        suite.set("Runtime", runtime);
        suite.set("Upscaler", self.e.text("JAXE_UPSCALER"));
        suite.set("Fsr31", super::boolean(self.has_fsr31()));
        suite.set("Gen", generation(self.hw.generation));
        suite
    }

    /// The upscaler's lines in the game's file, which F10 changes live.
    pub fn game_lines(&mut self) {
        // Only a 3.x pick pins frame generation: there is none in 4.1, so a 4.x pick keeps the newest.
        let version = self.s.get("FsrVersion");
        if self.is("JAXE_FRAME_GENERATOR", "fsr")
            && let Some(own) = version.get(..3)
            && own.starts_with("3.")
            && own.ends_with(|c: char| c.is_ascii_digit())
        {
            let own = own.to_owned();
            self.e.set("JAXE_FSR_FG_VERSION", own);
        }
        self.game
            .set("upscaler_mode", links::game_quality(&self.quality));
        let version = if is_one_of(&self.upscaler, &["Game", "Off"]) {
            "off"
        } else if !self.upscaler.eq_ignore_ascii_case("FSR") {
            // F10 leaves XeSS as it was started.
            "default"
        } else if self.s.is("FsrVersion", "Auto") {
            links::game_fsr_version("4.1 (FSR 4)")
        } else {
            links::game_fsr_version(self.s.get("FsrVersion"))
        };
        self.game.set("fsr_version", version);
    }
}

/// `Get-UltrawideSize`: `auto` when the primary monitor is wide enough for it, or the size picked.
fn ultrawide_size(pick: &str, screen: Screen) -> Option<&str> {
    if pick.eq_ignore_ascii_case("Off") {
        return None;
    }
    if starts_with(pick, "Auto") {
        let ratio = f64::from(screen.width) / f64::from(screen.height);
        return (ratio > 1.85).then_some("auto");
    }
    pick.split(' ').next().filter(|size| !size.is_empty())
}

/// `Remove-Star`: the mark of the best choice taken off.
pub(super) fn without_star(value: &str) -> &str {
    value.strip_prefix('★').map_or(value, str::trim_start)
}

/// `^(\d+)\s*%?$`, or 100.
fn percent(value: &str) -> u32 {
    let number = value.strip_suffix('%').unwrap_or(value).trim_end();
    if super::plan::is_number(number) {
        number.parse().unwrap_or(100)
    } else {
        100
    }
}
