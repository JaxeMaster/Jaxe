//! The values `Set-AmdNr` writes into `amdnr\OptiScaler.ini`.

use crate::pairs::Pairs;

use super::Kit;
use super::amdnr::is_off;
use super::opti::{FSR_FILES, NO_INPUTS};
use super::optini::Changes;

/// The value behind the first name that `value` is, or `other`: a `switch` of PowerShell.
fn pick<'a>(value: &str, names: &[(&str, &'a str)], other: &'a str) -> &'a str {
    let hit = names.iter().find(|(n, _)| value.eq_ignore_ascii_case(n));
    hit.map_or(other, |(_, v)| v)
}

const ON_OFF: [(&str, &str); 2] = [("On", "true"), ("Off", "false")];

fn truth(on: bool) -> &'static str {
    if on { "true" } else { "false" }
}

/// `otter`: whether OtterRR's plugin is beside the proxy.
pub fn wanted(kit: &Kit, nr: &Pairs, otter: bool) -> Changes {
    let is = |name: &str, value: &str| nr.text(name).eq_ignore_ascii_case(value);
    let mut set = Changes::default();
    let upscaler = if is("Upscaler", "xess") {
        "xess"
    } else {
        "ffx"
    };
    set.section("Upscalers", &[("Dx12Upscaler", upscaler)]);
    let spoof = if is("Spoofing", "Auto") {
        "auto"
    } else {
        "false"
    };
    set.section(
        "Spoofing",
        &[("Dxgi", spoof), ("StreamlineSpoofing", spoof)],
    );
    libraries(kit, nr, &mut set);
    let key = pick(
        nr.text("MenuKey"),
        &[
            ("Insert", "0x2D"),
            ("End", "0x23"),
            ("Page Up", "0x21"),
            ("Page Down", "0x22"),
            ("F11", "0x7A"),
            ("F12", "0x7B"),
            ("Pause", "0x13"),
        ],
        "0x24",
    );
    set.section("Menu", &[("ShortcutKey", key)]);
    set.section("Log", &[("LogToFile", "false")]);
    set.section(
        "Inputs",
        &[
            ("EnableDlssInputs", "false"),
            ("EnableXeSSInputs", "true"),
            ("EnableFsr2Inputs", "false"),
            ("EnableFsr3Inputs", "false"),
            ("EnableFfxInputs", "true"),
            ("UseFfxInputs", "true"),
        ],
    );
    if otter {
        set.section("Plugins", &[("LoadAsiPlugins", "true")]);
    }
    fsr(nr, &mut set);
    frame_generation(nr, &mut set);
    ray_regeneration(nr, &mut set);
    neural(nr, &mut set);
    extras(nr, &mut set);
    set
}

fn libraries(kit: &Kit, nr: &Pairs, set: &mut Changes) {
    set.section("Libraries", &FSR_FILES);
    set.set(
        "Libraries",
        "FfxDx12RRPath",
        r"OptiScaler\amd_fidelityfx_denoiser_dx12.dll",
    );
    set.set(
        "Libraries",
        "FfxDx12RCPath",
        r"OptiScaler\amd_fidelityfx_radiancecache_dx12.dll",
    );
    // FSR 4 Fast has its own upscaler: a fixed path would load the stock one instead.
    let fast = nr.text("Fsr4Fast");
    if !fast.is_empty() && !fast.eq_ignore_ascii_case("Off (Stock)") {
        set.set("Libraries", "FfxDx12SRPath", "auto");
    }
    for (key, name) in [
        ("XeSSPath", "libxess.dll"),
        ("XeFGPath", "libxess_fg.dll"),
        ("XeLLPath", "libxell.dll"),
    ] {
        if kit.bin.join("xess").join(name).exists() {
            set.set("Libraries", key, &format!(r"xess\{name}"));
        }
    }
}

/// The version of FSR 4 and its Fast shaders for RDNA 2, 3 and integrated graphics. RDNA 4 keeps its own.
fn fsr(nr: &Pairs, set: &mut Changes) {
    let is = |name: &str, value: &str| nr.text(name).eq_ignore_ascii_case(value);
    let fast = pick(
        nr.text("Fsr4Fast"),
        &[
            ("Exact", "exact"),
            ("Lossy", "lossy"),
            ("Exact Experimental", "exact-experimental"),
            ("Lossy Experimental", "lossy-experimental"),
        ],
        "off",
    );
    let fast = if is("Gen", "RDNA4") { "off" } else { fast };
    set.section("FSR", &[("Fsr4FastShaders", fast)]);
    if is("Fsr31", "True") {
        set.set("FSR", "UpscalerIndex", "1");
    }
    if fast.ends_with("-experimental") {
        set.set("FSR", "UpscalerVersion", "4.1.2");
        if is("Gen", "RDNA2") || is("Gen", "RDNA3.5") {
            set.set("FSR", "Fsr4GpuSupport", "2");
        }
    }
}

/// XeFG up to 6x, or FSR 2x.
fn frame_generation(nr: &Pairs, set: &mut Changes) {
    let is = |name: &str, value: &str| nr.text(name).eq_ignore_ascii_case(value);
    let mode = nr.text("FgMode").to_ascii_lowercase();
    let count = mode
        .strip_prefix("xefg ")
        .and_then(|m| m.strip_suffix('x'))
        .filter(|n| n.len() == 1)
        .and_then(|n| n.parse::<i32>().ok());
    let Some(count) = count else {
        let values: &[_] = if mode == "fsr-fg 2x" {
            &[
                ("Enabled", "true"),
                ("FGInput", "auto"),
                ("FGOutput", "fsrfg"),
                ("DisableHudless", "false"),
            ]
        } else {
            &[("Enabled", "false")]
        };
        return set.section("FrameGen", values);
    };
    set.section(
        "FrameGen",
        &[
            ("Enabled", "true"),
            ("FGInput", "xefg"),
            ("FGOutput", "xefg"),
            ("DisableHudless", "false"),
        ],
    );
    let between = (count - 1).to_string();
    let dynamic = is("DynamicMfg", "On");
    let (extra, paced, latency) = match nr.text("FgPacing") {
        p if p.eq_ignore_ascii_case("Low latency") => ("false", "false", "true"),
        p if p.eq_ignore_ascii_case("Smooth (Extra pacing)") => ("true", "true", "auto"),
        _ => ("auto", "auto", "auto"),
    };
    set.section(
        "XeFG",
        &[
            ("InterpolationCount", &between),
            ("OverrideInterpolationCount", &between),
            ("MaxInterpolatedFrames", &between),
            ("UnlockMFG", "true"),
            ("IgnoreInitChecks", "true"),
            ("AllowOnThisGame", "true"),
            ("UIComposition", "auto"),
            ("DynamicMFG", truth(dynamic)),
            ("ExtraPacing", extra),
            ("PaceOnSwapchain", paced),
            ("LatencyReduction", latency),
        ],
    );
    let target = nr.text("MfgTargetFps");
    if dynamic && !target.is_empty() && target.bytes().all(|b| b.is_ascii_digit()) {
        set.set("XeFG", "FramerateTargetDMFG", target);
    }
    set.section("Inputs", &NO_INPUTS);
    let others = ["RayRegen", "Rtgi", "Gi", "Look"];
    if !is_off(nr.text("Runtime")) || others.iter().any(|name| !is(name, "Off")) {
        set.set("Inputs", "EnableFfxInputs", "true");
        set.set("Inputs", "UseFfxInputs", "true");
    }
}

/// FSR-RR 4.1.2 or WrongGPU-RR.
fn ray_regeneration(nr: &Pairs, set: &mut Changes) {
    let value = nr.text("RayRegen");
    if value.eq_ignore_ascii_case("Off") {
        return set.section("DLSSD", &[("ForceDlssRr", "false")]);
    }
    let backend = pick(
        value,
        &[("FSR-RR (4.1.2)", "fsrrr"), ("WrongGPU-RR", "wronggpu")],
        "auto",
    );
    let switch = |name| pick(nr.text(name), &ON_OFF, "auto");
    let traced = switch("RrPathTraced");
    let bias = pick(
        nr.text("RrStability"),
        &[
            ("Stable", "0.75"),
            ("Responsive", "0.25"),
            ("Default", "0.50"),
        ],
        "auto",
    );
    set.section(
        "FSR-RR",
        &[
            ("RrBackend", backend),
            ("FfxDenoiserAllowPreRdna4", switch("RrPreRdna4")),
            ("FfxDenoiserPathTracedProfile", traced),
            ("FfxDenoiserPathTracedTemporal", traced),
            ("FfxDenoiserSkinSmoothing", switch("RrSkinSmooth")),
            ("FfxDenoiserStabilityBias", bias),
        ],
    );
    set.section("DLSSD", &[("ForceDlssRr", "true")]);
}

/// The neural runtime: Mochi, lmxxf or Daniel's NeuralHub.
fn neural(nr: &Pairs, set: &mut Changes) {
    let is = |name: &str, value: &str| nr.text(name).eq_ignore_ascii_case(value);
    let on = !is_off(nr.text("Runtime"));
    let hub = truth(is("Runtime", "Daniel NeuralHub"));
    set.section(
        "DLSS",
        &[("NeuralHubEnabled", hub), ("NeuralHubNrEnabled", hub)],
    );
    set.section("DlssNr", &[("Enabled", truth(on))]);
    if !on {
        return;
    }
    let switch = |name| pick(nr.text(name), &ON_OFF, "auto");
    // "" and Auto both leave a number to the runtime.
    let number = |name, auto| match nr.text(name) {
        "" => auto,
        n if n.eq_ignore_ascii_case("Auto") => auto,
        n => n,
    };
    let backend = pick(
        nr.text("Runtime"),
        &[
            ("Mochi (Direct D3D12 ACO)", "mochizuki"),
            ("lmxxf", "lmxxf"),
            ("Daniel NeuralHub", "daniel"),
        ],
        "auto",
    );
    let style = pick(
        nr.text("Style"),
        &[
            ("Standard", "standard"),
            ("Natural", "natural"),
            ("Cinematic", "cinematic"),
            ("Balanced Cinema", "balanced_cinema"),
            ("Full Look", "full_look"),
        ],
        "auto",
    );
    let placement = nr.text("Placement").to_ascii_lowercase();
    let after = placement.starts_with("after");
    let passes = pick(
        nr.text("Passes"),
        &[("1", "1"), ("2", "2"), ("3", "3")],
        "1",
    );
    let scale = pick(
        nr.text("WorkingScale"),
        &[
            ("100%", "1.0"),
            ("85%", "0.85"),
            ("75%", "0.75"),
            ("67%", "0.67"),
            ("50%", "0.50"),
        ],
        "auto",
    );
    let halo = pick(
        nr.text("HaloGuard"),
        &[
            ("Off", "0.0"),
            ("0.50", "0.50"),
            ("0.65", "0.65"),
            ("0.75", "0.75"),
        ],
        "auto",
    );
    let adaptive = is("Interleave", "Adaptive");
    let interleave = adaptive || is("Interleave", "On (Faster)");
    let skin = truth(!is("SkinProtect", "Off"));
    let fast = switch("FastMode");
    let values = [
        ("NrBackend", backend),
        ("Style", style),
        ("AmdPlacement", if after { "post" } else { "pre" }),
        ("RunBeforeSR", truth(!after)),
        ("Passes", passes),
        ("WorkingScale", scale),
        ("AmdFinalImage", truth(is("FinalImage", "On"))),
        ("Intensity", number("Intensity", "auto")),
        ("AmdTemporalStability", number("Temporal", "0.65")),
        ("SkinProtection", skin),
        ("AmdFaceDetail", skin),
        (
            "MochizukiRenoSkinIndependent",
            truth(!is("SkinIndep", "Off")),
        ),
        ("AmdLmxxfEdgeGuard", halo),
        ("AmdInterleave", truth(interleave)),
        ("AmdInterleaveAdaptive", truth(adaptive)),
        ("AmdInterleaveModelHistory", switch("ChainedHist")),
        ("AmdLmxxfFastMode", fast),
        ("AmdDanielFastMode", fast),
        ("AmdDynamicRes", truth(is("DynamicRes", "On"))),
        ("AmdNeuralLighting", switch("NeuralLight")),
    ];
    for (key, value) in values {
        set.set("DlssNr", key, value);
    }
}

/// RTGI, AMD GI and AMD Look.
fn extras(nr: &Pairs, set: &mut Changes) {
    for (name, section) in [("Rtgi", "AmdRtgi"), ("Gi", "AmdGi")] {
        let value = nr.text(name);
        if value.eq_ignore_ascii_case("Off") {
            set.section(section, &[("Enabled", "false")]);
        } else {
            let quality = pick(value, &[("Low", "1"), ("Medium", "2")], "3");
            set.section(section, &[("Enabled", "true"), ("Quality", quality)]);
        }
    }
    let look = nr.text("Look");
    if look.eq_ignore_ascii_case("Off") {
        return set.section("AmdLook", &[("Enabled", "false")]);
    }
    let appearance = pick(
        look,
        &[("Subtle", "0"), ("Balanced", "1"), ("Vivid", "2")],
        "auto",
    );
    let no_guard = nr.text("HaloGuard").eq_ignore_ascii_case("Off");
    set.section(
        "AmdLook",
        &[
            ("Enabled", "true"),
            ("Appearance", appearance),
            ("AntiHalo", if no_guard { "false" } else { "auto" }),
        ],
    );
}

/// What the performance panel says is on: `MOCHI X2 + RTGI`.
pub fn shown(nr: &Pairs) -> String {
    let runtime = nr.text("Runtime");
    let mut parts = vec![];
    if !is_off(runtime) {
        let name = runtime.split(' ').next().unwrap_or("").to_uppercase();
        parts.push(format!("{name} X{}", nr.text("Passes")));
    }
    for (name, label) in [("Rtgi", "RTGI"), ("Gi", "GI"), ("Look", "LOOK")] {
        if !is_off(nr.text(name)) {
            parts.push(label.to_owned());
        }
    }
    parts.join(" + ")
}
