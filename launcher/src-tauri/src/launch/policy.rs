//! Groups of switches that belong together: the `Set-*` functions `Get-Launch` calls.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::hardware::Hardware;
use crate::pairs::Pairs;
use crate::settings::Settings;

/// The low end's global illumination, also in `plan::LOW`.
pub const LOW_GLOBAL_ILLUMINATION: &str = "medium";

/// `Set-RadeonLighting`: the lighting fix needs the ordered graphics queue and its own shaders. Returns the Advanced
/// switches it took out of `extra`, this launch's copy, because they would undo it; diagnostics and unrelated switches
/// stay.
pub fn set_radeon_lighting(e: &mut Pairs, extra: &mut Pairs) -> Vec<String> {
    // Broad probe captures would disable the limit trace and change the synchronization under test.
    const OFF: [&str; 5] = [
        "JAXE_ASYNC_COMPUTE",
        "JAXE_PROBE_CHAIN",
        "JAXE_GUIDE_LEGACY",
        "JAXE_RT_FAST_TRACE",
        "JAXE_ALIAS_SHARE",
    ];
    const ON: [&str; 16] = [
        "JAXE_BARRIER_ORDER_FIX",
        "JAXE_RT_CURRENT_FRAME",
        "JAXE_LOCAL_SHADOW_ISOLATION",
        "JAXE_FINAL_GATHER_0",
        "JAXE_FINAL_GATHER_1",
        "JAXE_FINAL_GATHER_SYNC",
        "JAXE_FIXED_PARITY",
        "JAXE_GI_HISTORY",
        "JAXE_GI_NORMALS",
        "JAXE_REFLECTION_TRACK",
        "JAXE_SIGNED_GUIDE",
        "JAXE_RDNA_REFLECTIONS",
        "JAXE_REFLECTION_RULES",
        "JAXE_REFLECTION_SYNC",
        "JAXE_PROBE_CHAIN_SYNC",
        "JAXE_IRRADIANCE_GUARD",
    ];
    const QUIET: [&str; 9] = [
        "JAXE_ONE_QUEUE",
        "JAXE_LIGHTING_SYNC",
        "JAXE_LIGHTING_PROBES",
        "JAXE_LIGHTING_DEEP",
        "JAXE_LIGHTING_STATS",
        "JAXE_LIGHTING_EDGES",
        "JAXE_REFLECTION_PROBES",
        "JAXE_PROBE_WRITERS",
        "JAXE_FILTER_STATS",
    ];
    e.set("JAXE_FAST_COMPUTE_SHADERS", "b1317a69b11072be");
    e.set("JAXE_SUBRENDER_WORKERS", 5);
    for name in [
        "JAXE_SMART_TRIM",
        "JAXE_COMPACT_HEAPS",
        "JAXE_VIEW_RESIDENCY",
        "JAXE_OBJECT_DIRECT",
        "JAXE_COPY_ON_GRAPHICS",
    ] {
        e.remove(name);
    }
    let values = OFF.map(|name| (name, "0")).into_iter();
    let values = values.chain(ON.map(|name| (name, "1")));
    for (name, value) in values.clone().chain(QUIET.map(|name| (name, "0"))) {
        e.set(name, value);
    }
    e.set("JAXE_LIGHTING_MONITOR", 1);
    e.set("JAXE_IRRADIANCE_LIMIT_TRACE", 1);

    let mut taken = Vec::new();
    for (name, value) in values {
        if extra.get(name).is_some_and(|own| own != value) {
            extra.remove(name);
            taken.push(name.to_owned());
        }
    }
    if replaces_guarded_shaders(extra.text("JAXE_FAST_COMPUTE_SHADERS")) {
        extra.remove("JAXE_FAST_COMPUTE_SHADERS");
        taken.push("JAXE_FAST_COMPUTE_SHADERS".to_owned());
    }
    taken
}

/// The fast compute shaders run last. All of them, or one of these four, replace guarded FinalGather and history
/// shaders. Other lists and an explicit Off are fine.
fn replaces_guarded_shaders(list: &str) -> bool {
    static GUARDED: OnceLock<Regex> = OnceLock::new();
    let guarded = GUARDED.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^|,)\s*(2dc364df5d3278b8|940c2635dc1312f4|34fb51b8a0312e82|f0c91b4d2578f5bf)\s*(?:,|$)",
        )
        .expect("a valid pattern")
    });
    is_one_of(list, &["1", "on", "true", "yes", "all"]) || guarded.is_match(list)
}

/// The shaders of the lighting fix, under `bin\shader-replace`. A fast compute shader with the same hash cannot stand in
/// for them.
pub const LIGHTING: [&str; 12] = [
    "radeon-lighting/4e816e1ef600ddcf",
    "radeon-lighting/559d9f0184e15fe3",
    "radeon-lighting/b1eb5db361c10621",
    "radeon-lighting/c07823591d4c66c0",
    "radeon-lighting/f22a76fcb967ee59",
    "radeon-lighting/f607780aa8e502d0",
    "radeon-lighting/finalgather-static/2dc364df5d3278b8",
    "radeon-lighting/finalgather-static/940c2635dc1312f4",
    "radeon-lighting/lighting-history/34fb51b8a0312e82",
    "radeon-lighting/lighting-history/f0c91b4d2578f5bf",
    "radeon-lighting/lighting-history/stability/34fb51b8a0312e82",
    "fast-cs/b1317a69b11072be",
];

/// `Test-RadeonLightingFiles`.
pub fn has_radeon_lighting(shaders: &Path) -> bool {
    let there = |name: &&str| shaders.join(format!("{name}.compute.dxil")).is_file();
    LIGHTING.iter().all(there)
}

/// `Test-MeshGuardGpu`: the cards whose drivers fail on the game's indirect mesh draws.
pub fn is_mesh_guard_gpu(hw: &Hardware) -> bool {
    static CARDS: OnceLock<Regex> = OnceLock::new();
    let cards = CARDS.get_or_init(|| {
        Regex::new(r"(?i)\bRX\s*(6700\s*(M|XT)|7900\s*XTX?)\b").expect("a valid pattern")
    });
    cards.is_match(&hw.gpu)
}

/// Profile uses the adapter reported by the engine, even under Classic rules.
pub(super) fn reported_mesh(hw: &Hardware) -> bool {
    static MODEL: OnceLock<Regex> = OnceLock::new();
    hw.is_amd
        && MODEL
            .get_or_init(|| Regex::new(r"(?i)\bRX\s*7900\s*XTX?\s*$").expect("valid model"))
            .is_match(&hw.gpu)
}

pub(super) fn rx5000(hw: &Hardware) -> bool {
    static MODEL: OnceLock<Regex> = OnceLock::new();
    static PCI: OnceLock<Regex> = OnceLock::new();
    hw.is_amd
        && (MODEL
            .get_or_init(|| Regex::new(r"(?i)\bRX\s*5[3567]00(?:M|XT)?\b").expect("valid model"))
            .is_match(&hw.gpu)
            || hw.adapters.iter().any(|a| {
                a.name.eq_ignore_ascii_case(&hw.gpu)
                    && PCI
                        .get_or_init(|| {
                            Regex::new(r"(?i)VEN_1002&DEV_73[146][0-9a-f]\b").expect("valid device")
                        })
                        .is_match(&a.pnp_id)
            }))
}

/// `Set-UploadPolicy`. Auto keeps the shipped direct feed. Advanced switches are applied last.
pub fn set_upload(s: &Settings, e: &mut Pairs) {
    let direct = !is_one_of(s.get("UploadMode"), &["Staged", "Off"]);
    e.set("JAXE_FEED_DIRECT", i32::from(direct));
    if s.is("UploadMode", "Off") {
        e.set("JAXE_GPU_UPLOAD", 0);
    }
    if s.on("DirectObjects") {
        e.set("JAXE_OBJECT_DIRECT", 1);
    }
    if s.is("DirectObjects", "Off") {
        e.set("JAXE_OBJECT_DIRECT", 0);
    }
    if s.on("DirectPieces") {
        e.set("JAXE_PIECES_DIRECT", 1);
    }
    let reserve = s.get("UploadReserve");
    if let Some(size) = ["512", "1024", "2048"]
        .iter()
        .find(|size| reserve.eq_ignore_ascii_case(&format!("{size} MB")))
    {
        e.set("JAXE_UPLOAD_RESERVE_MB", size);
    }
}

/// `Set-StreamPolicy`. The engine picks a profile for the graphics card it runs on, which may differ from the
/// launcher's on a PC with two; explicit budgets still win.
pub fn set_stream(hw: &Hardware, s: &Settings, series_s: bool, e: &mut Pairs, old_engine: bool) {
    let managed = !s.is("MemoryManagement", "Off");
    set_missing(e, "JAXE_MEMORY_AUTO", i32::from(managed));
    if !s.is("StreamBudget", "Auto") {
        set_missing(e, "JAXE_STREAM_AUTO", 0);
        return;
    }
    // Keep the native admission budget for required UI loads.
    if hw.is_amd {
        set_missing(e, "JAXE_STREAM_KEEP_TOTAL", 1);
    }
    // The explicit reclaim opt-in for larger cards works without the automatic choice of a profile. Its pool settings
    // can still be overridden.
    if hw.vram_gb > 12 && e.text("JAXE_VRAM_RECLAIM") == "1" && managed {
        set_missing(e, "JAXE_STREAM_AUTO", 1);
    }
    // Only the older engine needs a policy for small cards from the launcher.
    let small = old_engine && (1..8).contains(&hw.vram_gb) && hw.vram_gb != 6;
    // The engine takes the default floor from the active console. Explicit floors stay.
    if e.text("JAXE_STREAM_AUTO") == "1" || small {
        let floor = if series_s { 2000 } else { 3600 };
        set_missing(e, "JAXE_STREAM_FLOOR_MB", floor);
    }
    if small && managed {
        set_missing(e, "JAXE_STREAM_AUTO", 1);
        set_missing(e, "JAXE_VRAM_TARGET_PCT", 88);
    }
}

fn set_missing(e: &mut Pairs, name: &str, value: i32) {
    if !e.contains(name) {
        e.set(name, value);
    }
}

/// `Set-LensEffects`, for an engine that has them. Native leaves all of them out. The multiplier in F10 and the last
/// custom values stay when the preset changes.
pub fn set_lens_effects(s: &Settings, e: &mut Pairs) {
    if s.is("LensEffects", "Soft") {
        e.set("JAXE_STARBURST", 65);
        e.set("JAXE_LENS_GHOSTS", 50);
        e.set("JAXE_SOFT_BLOOM", 1);
        return;
    }
    for (key, name) in [
        ("StarburstStrength", "JAXE_STARBURST"),
        ("GhostStrength", "JAXE_LENS_GHOSTS"),
    ] {
        // 100 % is the game's own.
        let steps = (0..100).step_by(5).map(|n| n.to_string());
        let mut steps = steps.filter(|n| s.get(key).strip_suffix('%') == Some(n));
        if let Some(strength) = steps.next() {
            e.set(name, strength);
        }
    }
    let mut on = |key: &str, values: &[&str], name: &str| {
        if is_one_of(s.get(key), values) {
            e.set(name, 1);
        }
    };
    on("LensBloom", &["Soft"], "JAXE_SOFT_BLOOM");
    on("LensPrecision", &["Glare", "Both"], "JAXE_GLARE_PRECISION");
    on("LensPrecision", &["Bloom", "Both"], "JAXE_BLOOM_PRECISION");
    let exposure = "LensExposure";
    on(
        exposure,
        &["Stabilize transitions", "Both"],
        "JAXE_EXPOSURE_WAIT",
    );
    on(
        exposure,
        &["Upscaler auto exposure", "Both"],
        "JAXE_UPSCALER_AUTO_EXPOSURE",
    );
}

/// `Set-ReflectionSettings`. Ultra traces car paint at full size with global illumination on High, which the engine uses
/// for such a session; an explicit pick stays on disk.
pub fn set_reflections(game: &mut Pairs, s: &Settings, low: bool) {
    let full = game
        .text("reflection_quality")
        .eq_ignore_ascii_case("ultra");
    game.set("full_size_reflections", if full { "on" } else { "off" });
    if low && s.is("D_global_illumination_quality", "Profile") {
        let quality = if full {
            "high"
        } else {
            LOW_GLOBAL_ILLUMINATION
        };
        game.set("global_illumination_quality", quality);
    }
}

/// `-in`: whether the value is one of these, whatever its case.
pub fn is_one_of(value: &str, list: &[&str]) -> bool {
    list.iter().any(|own| own.eq_ignore_ascii_case(value))
}

#[cfg(test)]
mod profile_models {
    use super::*;

    #[test]
    fn only_the_intended_adapters_get_each_profile() {
        for (name, mesh, spatial) in [
            ("RX 7900 XT", true, false),
            ("AMD Radeon RX 7900 XTX", true, false),
            ("RX 7900 GRE", false, false),
            ("RX 6700 XT", false, false),
            ("RX 9070 XT", false, false),
            ("RX 5700 XT", false, true),
            ("RX 5500M", false, true),
            ("RX 580", false, false),
        ] {
            let mut hw = Hardware {
                gpu: name.to_owned(),
                is_amd: true,
                ..Hardware::default()
            };
            assert_eq!(reported_mesh(&hw), mesh, "{name}");
            assert_eq!(rx5000(&hw), spatial, "{name}");
            hw.is_amd = false;
            assert!(!reported_mesh(&hw) && !rx5000(&hw));
        }
    }
}

#[cfg(test)]
mod profile_launch {
    use crate::hardware::Hardware;
    use crate::launch::{Run, Surroundings, plan_in};
    use crate::testing;

    #[test]
    fn mesh_profile_uses_the_probed_card_and_keeps_manual_overrides() {
        let test = testing::ctx("mesh-profile");
        let mut settings = test.settings();
        settings.set("MeshGuard", "Profile");
        let classic = Hardware {
            gpu: "RX 9070 XT".into(),
            is_amd: true,
            ..Hardware::default()
        };
        let mut around = Surroundings::default();
        let launch = |s, a| plan_in(&test.ctx, &classic, s, Run::Preview, None, a).env;
        assert_eq!(
            launch(&settings, &around).text("JAXE_GUARD_MESH_INDIRECT"),
            "0"
        );
        around.adapter = Some(Hardware {
            gpu: "RX 7900 XTX".into(),
            is_amd: true,
            ..Hardware::default()
        });
        let env = launch(&settings, &around);
        assert_eq!(env.text("JAXE_GUARD_MESH_INDIRECT"), "reported");
        assert_eq!(env.text("JAXE_CABLE_BARRIER"), "full8");
        settings.set("Extra", "JAXE_CABLE_BARRIER=off");
        assert_eq!(launch(&settings, &around).text("JAXE_CABLE_BARRIER"), "off");
        settings.set("Extra", "JAXE_GUARD_MESH_INDIRECT=0");
        let env = launch(&settings, &around);
        assert_eq!(env.text("JAXE_GUARD_MESH_INDIRECT"), "0");
        assert!(!env.contains("JAXE_MESH_GUARD_LITE"));
    }
}
