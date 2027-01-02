//! The steps of a plan about the engine: input, stability, memory, threads, shaders, looks and tests.

use std::fs;

use crate::hardware::Gen;

use super::plan::{Draft, is_number, starts_with, text};
use super::policy::{is_mesh_guard_gpu, is_one_of, set_upload};
use super::{Run, links, profile};

impl Draft<'_> {
    pub fn window_and_input(&mut self) {
        let (s, e) = (&self.s, &mut self.e);
        // The No Signal fix, for monitors that go black when the game takes the screen: a window one pixel short and
        // no tearing keep Windows composing.
        if starts_with(s.get("Window"), "Borderless (") {
            e.set("JAXE_DISPLAY_MODE", "borderless");
            e.set("JAXE_BORDERLESS_SHORT", 1);
            e.set("JAXE_NO_TEARING", 1);
        } else {
            e.set("JAXE_DISPLAY_MODE", s.get("Window").to_lowercase());
        }
        self.game
            .set("display_mode", links::game_display(s.get("Window")));
        let keys = s.is("Controls", "Mouse and keyboard");
        let pad = s.is("Controls", "Controller only");
        let controls = match (keys, pad) {
            (true, _) => "mnk",
            (_, true) => "pad",
            _ => "auto",
        };
        e.set("JAXE_CONTROLS", controls);
        // The engine's own mouse and keyboard (aim, map, menus, prompts) as well.
        if pad {
            e.set("JAXE_MNK", 0);
        }
        let prompts = match s.get("Prompts").to_ascii_lowercase().as_str() {
            "keyboard" => "keys",
            "playstation" => "playstation",
            "xbox" => "xbox",
            _ if keys => "keys",
            _ => "",
        };
        if !prompts.is_empty() {
            e.set("JAXE_PROMPTS", prompts);
        }
        // With our FSR frame generation too, which tells the driver about each picture. The swap chains of XeSS and
        // OptiScaler do not.
        let anti_lag = s.on("AntiLag") && is_one_of(&self.frame_gen, &["Off", "FSR 2x"]);
        if anti_lag {
            e.set("JAXE_ANTILAG2", 1);
        }
        self.game
            .set("anti_lag", if anti_lag { "on" } else { "off" });
    }

    /// The crash fixes and what keeps the title's threads from crowding each other out.
    pub fn stability(&mut self) {
        let rdna2 = self.hw.generation == Gen::Rdna2;
        let older = self.is_rdna2_or_3();
        let (s, e) = (&self.s, &mut self.e);
        // For "device removed" on RX 6000. On an RX 9070 XT it made shadows under bridges flicker, so Auto is only for
        // RX 6000.
        let auto = s.is("CrashFix", "Auto");
        let all = s.is("CrashFix", "On (all AMD cards)");
        if all || (auto && rdna2) {
            e.set("JAXE_HEAP_FIRST_LANE", 1);
            e.set("JAXE_MESH_COUNTS", "exact");
        } else if s.is("CrashFix", "Off") {
            e.set("JAXE_HEAP_FIRST_LANE", 0);
        }
        // The separate RX 6000 engine predates these.
        if !self.old && rdna2 && self.hw.is_amd && (auto || all) {
            e.set("JAXE_RX6000_LIVE_LANES", 1);
            e.set("JAXE_RX6000_QUAD_EDGES", 1);
            e.set("JAXE_RX6000_GLASS_OPT", "both");
        }
        if s.is("MeshGuard", "Profile") {
            let adapter = self.around.adapter.as_ref().unwrap_or(self.hw);
            let targeted = !self.old && super::policy::reported_mesh(adapter);
            e.set(
                "JAXE_GUARD_MESH_INDIRECT",
                if targeted { "reported" } else { "0" },
            );
        } else if s.on("MeshGuard") || (s.is("MeshGuard", "Auto") && is_mesh_guard_gpu(self.hw)) {
            e.set("JAXE_GUARD_MESH_INDIRECT", 1);
        } else if s.is("MeshGuard", "Off") {
            e.set("JAXE_GUARD_MESH_INDIRECT", 0);
        }
        // The title's threads at above normal at most: the ones it lifts to the highest crowd out the ones they wait
        // for, which cost 13 to 28 % of the frames over 50 ms on a PC with 6 cores.
        e.set("JAXE_TITLE_PRIO_CLAMP", 1);
        // Every barrier sent as the game asks. Merging duplicates is only known to be safe on RX 9000.
        if older {
            e.set("JAXE_BARRIER_DEDUP", 0);
        }
    }

    /// The current engine's defaults, and the shader package of RX 6000 cards.
    pub fn engine_defaults(&mut self) {
        if !self.old {
            for name in [
                "JAXE_SUBMIT_AHEAD",
                "JAXE_SEND_AS_PREPARED",
                "JAXE_FOLD_SENDS",
                "JAXE_ASYNC_RESIDENT",
            ] {
                self.e.set(name, 1);
            }
            // Steam Input's action layout. Steam must run.
            if self.s.is("Controls", "Steam Controller Support") {
                self.e.set("JAXE_INPUT_BACKEND", "steam-controller-support");
            }
        }
        if self.rx_package {
            let shaders = text(&self.rx6000_shaders());
            self.e.set("JAXE_SHADER_REPLACE", shaders);
        }
    }

    pub fn rx6000_shaders(&self) -> std::path::PathBuf {
        self.install.bin().join("shader-replace-rx6000")
    }

    /// The scene turned by the mouse movement not read yet, when it is presented.
    pub fn frame_warp(&mut self) {
        let (s, e) = (&self.s, &mut self.e);
        if !s.on("FwOn") || self.run.is_bench() {
            return;
        }
        let share = |key: &str| s.get(key).trim_end_matches('%');
        e.set("JAXE_FRAME_WARP", 1);
        if s.on("FwWithFg") {
            e.set("JAXE_FRAME_WARP_WITH_FG", 1);
        }
        e.set("JAXE_FRAME_WARP_STRENGTH", share("FwStrength"));
        e.set("JAXE_FRAME_WARP_MAX_DEG", s.get("FwMaxDeg"));
        e.set("JAXE_FRAME_WARP_FOV", s.get("FwFov"));
        e.set("JAXE_FRAME_WARP_EDGE", s.get("FwEdge").to_lowercase());
        e.set("JAXE_FRAME_WARP_OVERSCAN", share("FwOverscan"));
        e.set("JAXE_FRAME_WARP_SMOOTH", share("FwSmooth"));
        let pad = s.get("FwPad");
        let pad = if s.is("FwPad", "Off") { "0" } else { pad };
        e.set("JAXE_FRAME_WARP_PAD_DPS", pad);
    }

    /// Measured on RX 9000 and on for every RDNA card since 2026-12-17: memory shared between render targets where
    /// that is safe, capped texture trim, compacted heaps, copies written in place, faster compute shaders. The RX 6000
    /// engine lacks most of them.
    pub fn radeon_defaults(&mut self) {
        let (rdna, e) = (self.rdna, &mut self.e);
        if rdna {
            for name in [
                "JAXE_SMART_TRIM",
                "JAXE_COMPACT_HEAPS",
                "JAXE_VIEW_RESIDENCY",
                "JAXE_OBJECT_DIRECT",
                "JAXE_FAST_COMPUTE_SHADERS",
                "JAXE_COPY_ON_GRAPHICS",
            ] {
                e.set(name, 1);
            }
        }
        // Sharing can tint water and grass.
        if self.hw.vram_gb >= 16 {
            e.set("JAXE_ALIAS_SHARE", 0);
        } else if rdna {
            e.set("JAXE_ALIAS_SHARE", 1);
        }
        if rdna {
            e.set("JAXE_ASYNC_COMPUTE", 1);
            e.set("JAXE_MESH_WAVE32", 1);
            e.set("JAXE_RT_FAST_TRACE", 1);
        }
        // Buffers no bigger than the monitor. The console's interface is 4K, so every PC presented that size and
        // Windows scaled it down, which pushed 8 GB cards over their budget.
        e.set("JAXE_PRESENT_CAP", 1);
    }

    pub fn memory_and_threads(&mut self) {
        let (threads, e) = (self.hw.threads, &mut self.e);
        e.set("JAXE_MEMORY_ORPHANS", 1);
        if threads >= 12 {
            e.set("JAXE_WAIT_SPIN_US", 50);
            e.set("JAXE_JOIN_WAKE", 1);
        }
        // The current engine budgets storage itself up to 16 logical processors.
        if threads > if self.old { 12 } else { 16 } {
            e.set("JAXE_DSTORAGE_WORKERS", 8);
        }
        // Every compute pipeline made while loading and none in play, where that meant freezes of seconds. It costs RAM,
        // so PCs with 16 GB keep making them when needed.
        if self.hw.ram_gb >= 23 {
            e.set("JAXE_LAZY_COMPUTE", 0);
        }
    }

    /// Crash data and debug mode. Returns whether a request that holds for one start is due: summaries and shader
    /// preparation make a plan too, but only Play can spend it, once the game runs.
    pub fn diagnostics(&mut self) -> (bool, bool) {
        let (s, e) = (&self.s, &mut self.e);
        let play = self.run == Run::Play;
        let first = play
            && self.hw.is_amd
            && s.is("SmoothOnce", "6")
            && !self.install.logs().join("dred-once").exists();
        let once = play && s.is("CrashData", "Next game");
        if first || once || s.on("CrashData") {
            e.set("JAXE_D3D12_DRED", 1);
        }
        if s.on("DebugMode") {
            e.set("JAXE_LOG", "info,jaxe_gpu=debug,jaxe_hle=debug,jaxe=debug");
            e.set("JAXE_D3D12_DRED", 1);
            e.set("JAXE_CARD_TIMES", 1);
            e.set("JAXE_PERF_LOG", 1);
            e.set("JAXE_STACKS", "120,600,1800");
        }
        if s.on("Overlay") {
            e.set("JAXE_PERF_OVERLAY", 1);
        }
        // The top left is the game's default.
        let corner = s.get("OverlayCorner").to_ascii_lowercase();
        if let "top right" | "bottom left" | "bottom right" = corner.as_str() {
            e.set("JAXE_PERF_CORNER", corner.replace(' ', "-"));
        }
        (first, once)
    }

    /// Texture filtering, V-Sync, and the frame rates outside play.
    pub fn frame_rates(&mut self) {
        let (s, e) = (&self.s, &mut self.e);
        // The title's anisotropic samplers at this level at least, and with "all textures" the others too.
        let filter = s.get("Anisotropy").to_ascii_lowercase();
        let level = filter.split('x').next().unwrap_or_default();
        if filter.contains('x') && is_number(level) {
            e.set("JAXE_ANISOTROPY", level);
            if filter.contains("all") {
                e.set("JAXE_ANISOTROPY_ALL", 1);
            }
        }
        if s.on("VSync") {
            e.set("JAXE_VSYNC", 1);
        }
        // AMD's own swap chain makes and paces the generated frame.
        let paced = s.is("FsrFgPacing", "AMD driver")
            || (s.is("FsrFgPacing", "Auto") && self.hw.generation == Gen::Rdna4);
        if paced && e.text("JAXE_FRAME_GENERATOR") == "fsr" {
            e.set("JAXE_FSR_FG_SWAPCHAIN", 1);
        }
        for (key, name) in [
            ("PauseFps", "JAXE_PAUSE_FPS"),
            ("LoadingFps", "JAXE_LOADING_FPS"),
            ("BackgroundFps", "JAXE_BACKGROUND_FPS"),
        ] {
            let rate = s.get(key);
            if is_number(rate) {
                e.set(name, rate);
            } else if s.is(key, "Off") && key != "BackgroundFps" {
                e.set(name, 0);
            }
        }
        // A frame begun early to catch up shows as judder with frame generation. Intel's swap chain paces its own.
        let pick = s.get("FrameGen");
        if !pick.is_empty() && !s.is("FrameGen", "Off") && !starts_with(pick, "XeSS") {
            e.set("JAXE_EVEN_PACING", 1);
        }
        if s.is("Compile", "Smooth") {
            e.set("JAXE_PIPELINE_SMOOTH", 1);
        }
    }

    /// The passes of the shader translation that are known to be good on a card.
    pub fn shader_translation(&mut self) {
        // Every pass, native 16-bit, half rounding, and the exact minimum and maximum by a comparison (bit 4096), which
        // the engine replaces by the card's own on AMD.
        const EVERY_CARD: u32 = 200_959;
        // Without bit 4096: an RX 6750 XT was "device removed" with it. With the optimizer, AMD's compiler failed on
        // about 90 compute programs of RX 6900 XTs.
        const RX_6000: u32 = 196_863;
        // Also the shader optimizer (bit 1 << 23, passes 31 << 18): 44.7 against 42.9 fps.
        const RADEON: u32 = 16_716_031;
        // The card's own half multiply-add. The engine checks for native 16-bit support.
        const HALF_MULTIPLY_ADD: u32 = 0x100_0000;
        // The card's own multiply for the console's older one: 60 against 54 fps. Elsewhere an infinity times zero
        // could spread through the indirect light.
        const OWN_MULTIPLY: u32 = 256;
        let passes = match self.hw.generation {
            Gen::Rdna2 => RX_6000,
            _ if !self.rdna => EVERY_CARD,
            Gen::Rdna3 => RADEON | HALF_MULTIPLY_ADD,
            Gen::Rdna4 => RADEON | OWN_MULTIPLY,
            _ => RADEON,
        };
        self.e.set("JAXE_SHADER_OPT", passes);
        // Only for the shader of the screen probes.
        if !self.old {
            let probe = match self.s.get("ShaderOptimizer").to_ascii_lowercase().as_str() {
                "original" => "base",
                "split joins" => "split",
                "place" => "place",
                "combined" => "both",
                _ => "auto",
            };
            self.e.set("JAXE_PROBE_OPT", probe);
        }
    }

    /// Uploads, add-ons, the overlay's colours, the looks and shader preparation. Returns the package version.
    pub fn content_and_looks(&mut self) -> String {
        set_upload(&self.s, &mut self.e);
        let (s, e) = (&self.s, &mut self.e);
        // The frame reset after loads makes the renderer's resources again. Afterwards the frame rate fell on 8 GB cards.
        if self.hw.vram_gb < 12 {
            e.set("JAXE_LOAD_RESET", 0);
        }
        if s.on("FirstPerson") {
            e.set("JAXE_FIRST_PERSON", "on");
        }
        // Owned unless switched off: saves made with their items need them.
        if s.is("Ultimate", "Off") {
            e.set("JAXE_OWNED_ADDONS", 0);
        }
        if s.is("Mods", "Off") {
            e.set("JAXE_NO_MODS", 1);
        }
        // The dark look of the game's F1 and F10 overlays instead of the bright purple one.
        if is_one_of(s.get("Theme"), &["Red", "Santos", "Gold"]) {
            e.set("JAXE_THEME", "red");
        }
        let (accent, back) = profile::theme_colors(s.get("Theme"));
        // The player's own theme, where it has these.
        let own = &self.overlay;
        e.set("JAXE_THEME_ACCENT", own.accent.as_deref().unwrap_or(accent));
        e.set("JAXE_THEME_BG", own.back.as_deref().unwrap_or(back));
        // Apart from what an Advanced switch makes of it later. Empty without the file, unlike `Install::version`.
        let release = fs::read_to_string(self.install.root.join("version.txt")).unwrap_or_default();
        let release = release.trim_start_matches('\u{feff}').trim().to_owned();
        e.set("JAXE_RELEASE", &release);
        if s.on("Vignette") {
            e.set("JAXE_VIGNETTE", "on");
        }
        // Sent both ways: the engine keeps the title's when it is missing.
        let depth = if s.on("DepthOfField") { "on" } else { "off" };
        e.set("JAXE_DOF", depth);
        if s.is("SpeckleFilter", "Profile")
            && !self.old
            && !s.on("GenericProfile")
            && !(self.run.is_bench() && s.is("Profile", "High end"))
            && !self.extra.contains("JAXE_SHADER_REPLACE")
            && super::policy::rx5000(self.around.adapter.as_ref().unwrap_or(self.hw))
        {
            let inherited = std::env::var("JAXE_RDNA1_AUTO").unwrap_or_default();
            let mode = self.extra.get("JAXE_RDNA1_AUTO").unwrap_or(&inherited);
            if !is_one_of(mode.trim(), &["0", "off", "false"])
                && std::env::var_os("JAXE_MOTION_DENOISE").is_none_or(|v| v.is_empty())
            {
                e.set("JAXE_MOTION_DENOISE", "spatial");
            }
        }
        if s.on("SpeckleFilter") {
            e.set("JAXE_MOTION_DENOISE", 1);
        }
        if s.is("HeatHaze", "Off") {
            e.set("JAXE_HEAT_HAZE", 0);
        }
        for (key, name) in [
            ("WeatherFix", "JAXE_WEATHER_FIX"),
            ("RainFix", "JAXE_RAIN_FIX"),
        ] {
            e.set(name, i32::from(!s.is(key, "Off")));
        }
        // Needs HDR on in Windows for the monitor, or the picture stays SDR.
        if s.on("Hdr") || (s.is("Hdr", "Auto") && self.around.hdr) {
            let white = s.get("HdrPaperWhite");
            let white = Some(white).filter(|own| is_number(own));
            e.set("JAXE_HDR", 1);
            e.set(
                "JAXE_HDR_PAPER_WHITE",
                white.and_then(|own| own.parse::<i32>().ok()).unwrap_or(200),
            );
        }
        // For Play and Compile Shaders. The driver's own threads are limited apart from it, on Max too.
        let threads = match s.get("CompileThreads").to_ascii_lowercase().as_str() {
            "max" => "max",
            "fewer" => "medium",
            "few" => "low",
            _ => "",
        };
        if !threads.is_empty() {
            e.set("JAXE_PRELOAD_THREADS", threads);
        }
        // Part of the shader cache's key: a change makes every shader again.
        if let width @ ("32" | "64") = s.get("WaveWidth") {
            e.set("JAXE_HOST_MAX_WAVE", width);
        }
        // The render size follows the monitor unless a pick or a resolution says otherwise.
        e.set("JAXE_MATCH_MONITOR", 1);
        release
    }

    /// Diagnostics of one run, from the command line. Advanced switches still win.
    pub fn engine_tests(&mut self) {
        let (test, e) = (self.options, &mut self.e);
        if !(test.mesh_guard_test || test.mesh_lane_test || test.rx6700_test)
            || !self.hw.is_amd
            || self.run.is_bench()
        {
            return;
        }
        e.set("JAXE_D3D12_DRED", 1);
        e.set("JAXE_GUARD_MESH_INDIRECT", 1);
        e.set("JAXE_MESH_COUNTS", "exact");
        e.set("JAXE_HEAP_FIRST_LANE", 1);
        e.set("JAXE_LOG", "info");
        if test.mesh_lane_test {
            e.set("JAXE_HEAP_NONUNIFORM", "default,59b1ba494f18c894");
        }
        if test.rx6700_test {
            e.set("JAXE_TEST_RX6700XT", 1);
            e.set("JAXE_TEST_VRAM_GB", 12);
            e.set("JAXE_PRELOAD_THREADS", 24);
            e.set("JAXE_CARD_BUDGET_MB", 10_240);
        }
    }
}
