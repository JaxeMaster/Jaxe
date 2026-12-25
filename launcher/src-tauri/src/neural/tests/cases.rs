//! What both launchers do with the same install, plan and answers.

use serde_json::{Value, json};

use crate::ini::Document;
use crate::schema::schema;
use crate::settings::Settings;

use super::ends::{Files, is_companion};
use super::twin::{Case, Packages, bytes, compare, leak, zip};

/// Has every key that a launcher sets, the same keys where they are not to be changed, and text that must survive.
const NR_INI: &str = "; AMD-NR
[Upscalers]
Dx12Upscaler = auto
[Spoofing]
Dxgi = auto
StreamlineSpoofing = auto
[Libraries]
; paths
FfxDx12Path = auto
FfxDx12SRPath = auto
FfxDx12FGPath = auto
FfxDx12RRPath = auto
FfxDx12RCPath = auto
XeSSPath = auto
XeFGPath = auto
XeLLPath = auto
[Menu]
ShortcutKey = auto
Scale = 1.0
[Log]
LogToFile = auto
[Inputs]
EnableDlssInputs = auto
EnableXeSSInputs = auto
EnableFsr2Inputs = auto
EnableFsr3Inputs = auto
EnableFfxInputs = auto
UseFfxInputs = auto
[Plugins]
LoadAsiPlugins = auto
[FSR]
UpscalerIndex=auto
Fsr4FastShaders   = auto
UpscalerVersion = auto
Fsr4GpuSupport = auto
[FrameGen]
Enabled = auto
FGInput = auto
FGOutput = auto
DisableHudless = auto
[XeFG]
InterpolationCount = auto
OverrideInterpolationCount = auto
MaxInterpolatedFrames = auto
UnlockMFG = auto
IgnoreInitChecks = auto
AllowOnThisGame = auto
UIComposition = auto
DynamicMFG = auto
FramerateTargetDMFG = auto
ExtraPacing = auto
PaceOnSwapchain = auto
LatencyReduction = auto
[FSR-RR]
RrBackend = auto
FfxDenoiserAllowPreRdna4 = auto
FfxDenoiserPathTracedProfile = auto
FfxDenoiserPathTracedTemporal = auto
FfxDenoiserSkinSmoothing = auto
FfxDenoiserStabilityBias = auto
[DLSSD]
ForceDlssRr = auto
[DLSS]
Enabled = auto
NeuralHubEnabled = auto
NeuralHubNrEnabled = auto
[DlssNr]
Enabled = auto
NrBackend = auto
Style = auto
AmdPlacement = auto
RunBeforeSR = auto
Passes = auto
WorkingScale = auto
AmdFinalImage = auto
Intensity = auto
AmdTemporalStability = auto
SkinProtection = auto
AmdFaceDetail = auto
MochizukiRenoSkinIndependent = auto
AmdLmxxfEdgeGuard = auto
AmdInterleave = auto
AmdInterleaveAdaptive = auto
AmdInterleaveModelHistory = auto
AmdLmxxfFastMode = auto
AmdDanielFastMode = auto
AmdDynamicRes = auto
AmdNeuralLighting = auto
[AmdRtgi]
Enabled = auto
Quality = auto
[AmdGi]
Enabled = auto
Quality = auto
[AmdLook]
Enabled = auto
Appearance = auto
AntiHalo = auto
[Some Other-Part]
Enabled = auto
 Dxgi = kept
";

/// A program that makes a model: an `NRMODEL1` pack with one entry of four bytes. Refuses a DLL that says so.
fn extractor() -> &'static str {
    program(
        EXTRACTOR,
        &EXTRACTOR_ON_WINDOWS.replace("NAME", "CC_SMALL_FP8.bin"),
    )
}

fn native_extractor() -> &'static str {
    program(
        NATIVE_EXTRACTOR,
        &EXTRACTOR_ON_WINDOWS.replace("NAME", "CC_SILVER_AARDWOLD.bin"),
    )
}

/// A stand-in for a program: this script, or on Windows what the C# source makes, with a character for each byte.
fn program(script: &'static str, source: &str) -> &'static str {
    if cfg!(not(windows)) {
        return script;
    }
    let bytes = crate::testing::compiled(source);
    leak(bytes.into_iter().map(char::from).collect())
}

const EXTRACTOR: &str = "#!/bin/sh
case \"$(cat \"$1\")\" in *refused*) exit 3 ;; esac
printf 'NRMODEL1\\001\\000\\000\\000\\000\\000\\000\\000\\001\\000\\000\\000a\\045\\000\\000\\000\\000\\000\\000\\000\\004\\000\\000\\000\\000\\000\\000\\000data' > \"$2/CC_SMALL_FP8.bin\"
";
const NATIVE_EXTRACTOR: &str = "#!/bin/sh
# native
case \"$(cat \"$1\")\" in *refused*) exit 3 ;; esac
printf 'NRMODEL1\\001\\000\\000\\000\\000\\000\\000\\000\\001\\000\\000\\000a\\045\\000\\000\\000\\000\\000\\000\\000\\004\\000\\000\\000\\000\\000\\000\\000data' > \"$2/CC_SILVER_AARDWOLD.bin\"
";
const EXTRACTOR_ON_WINDOWS: &str = r#"using System.IO;
class Program {
    static int Main(string[] a) {
        if (File.ReadAllText(a[0]).Contains("refused")) return 3;
        var made = "NRMODEL1\u0001\0\0\0\0\0\0\0\u0001\0\0\0a\u0025\0\0\0\0\0\0\0\u0004\0\0\0\0\0\0\0data";
        File.WriteAllBytes(Path.Combine(a[1], "NAME"), System.Text.Encoding.ASCII.GetBytes(made));
        return 0;
    }
}"#;
const LAUNCHER_ON_WINDOWS: &str = r#"using System.IO;
class Program {
    static void Main() {
        var here = Path.GetDirectoryName(System.Reflection.Assembly.GetExecutingAssembly().Location);
        File.WriteAllText(Path.Combine(here, "opened"), "opened\n");
    }
}"#;
/// What an extractor writes.
const MODEL: &str =
    "NRMODEL1\u{1}\0\0\0\0\0\0\0\u{1}\0\0\0a\u{25}\0\0\0\0\0\0\0\u{4}\0\0\0\0\0\0\0data";
const INPUT: &str = "the player's nvngx_dlssnr.dll";

pub fn packages() -> Packages {
    let suite = [
        ("OptiScaler.dll", "suite dll"),
        ("OptiScaler.ini", NR_INI),
        ("AMDNRFinalImageFlow.dll", "flow"),
        ("OptiScaler/denoiser.dll", "denoiser"),
        ("OptiScaler/notes.txt", "notes"),
        ("dlssnr-amd/shaders/a.spv", "suite shader"),
        ("dlssnr-amd/shaders/runtime/r.spv", "suite runtime"),
        ("dlssnr-amd/CC_SMALL_FP8.delta.bin", "delta"),
        ("dlssnr-amd/CC_SILVER_AARDWOLD.bin", "suite model"),
        ("FSR4Fast/e.spv", "fast"),
        ("amdnr-version.txt", "not this one"),
    ];
    let mochi = [
        ("MochizukiNrRuntime.dll", "mochi dll"),
        ("model-tools/dlssnr_extract_model.exe", extractor()),
        ("dlssnr-amd/shaders/a.spv", "mochi shader"),
        ("dlssnr-amd/aco/x.nra", "kernel"),
    ];
    let xess = [
        ("bin/libxess.dll", "xess"),
        ("bin/libxess_fg.dll", "xess fg"),
        ("bin/libxell.dll", "xell"),
        ("bin/libxess_dx11.dll", "other"),
        ("inc/xess.h", "header"),
        ("LICENSE.txt", "Intel"),
    ];
    let anr = [
        ("Apex Neural Rendering FG/dlssg/nvngx_dlssg.dll", "anr"),
        ("Apex Neural Rendering FG/dlssg/nr_fg.ini", "theirs"),
        ("Apex Neural Rendering FG/readme.txt", "read"),
    ];
    let native = [
        ("nr/vodka_nr.dll", "native dll"),
        ("nr/dlssnr_extract_model.exe", native_extractor()),
        ("nr/licenses/a.txt", "licence"),
        ("nr/dlssnr-amd/aco/rdna3/d3d12_outer.nra", "3"),
        ("nr/dlssnr-amd/aco/rdna4/d3d12_outer.nra", "4"),
    ];
    let launcher = program(
        "#!/bin/sh\necho opened > \"$(dirname \"$0\")/opened\"\n",
        LAUNCHER_ON_WINDOWS,
    );
    Packages {
        files: vec![
            ("suite.zip", zip(&suite)),
            ("mochi.zip", zip(&mochi)),
            ("launcher.exe", bytes(launcher)),
            ("xess.zip", zip(&xess)),
            ("anr.zip", zip(&anr)),
            ("native.zip", zip(&native)),
            ("nvngx_dlssnr.dll", INPUT.into()),
            ("wrong.dll", "something else".into()),
        ],
        native_dll: "native dll",
        native_extractor: native_extractor(),
        extractor: extractor(),
        input: INPUT,
    }
}

fn case(name: &'static str, steps: Vec<Vec<Value>>) -> Case {
    let steps = steps.into_iter().flatten().collect();
    Case {
        name,
        packages: packages(),
        steps,
    }
}

fn write(path: &str, text: &str) -> Value {
    json!({ "op": "write", "path": path, "text": text })
}

/// A record of AMD-NR Launcher about a game it prepared.
fn record(name: &str, text: &str) -> Value {
    with(
        write(&format!("AMDNR/records/{name}"), text),
        "local",
        json!(true),
    )
}

fn remove(path: &str) -> Value {
    json!({ "op": "remove", "path": path })
}

fn op(op: &str, id: &str) -> Value {
    json!({ "op": op, "id": id })
}

fn offline() -> Value {
    json!({ "op": "online", "on": false })
}

fn running(on: bool) -> Value {
    json!({ "op": "running", "on": on })
}

/// The files of a package as an earlier launcher left them.
fn suite() -> Vec<Value> {
    vec![
        write("amdnr/OptiScaler.dll", "old suite dll"),
        write("amdnr/OptiScaler.ini", NR_INI),
        write("amdnr/AMDNRFinalImageFlow.dll", "old flow"),
        write("amdnr/OptiScaler/denoiser.dll", "old denoiser"),
        write("amdnr/OptiScaler/notes.txt", "old notes"),
        write("amdnr/dlssnr-amd/shaders/a.spv", "old shader"),
        write("amdnr/FSR4Fast/deep/e.spv", "old fast"),
    ]
}

fn mochi() -> Vec<Value> {
    vec![
        write("amdnr/MochizukiNrRuntime.dll", "old mochi"),
        write("amdnr/model-tools/dlssnr_extract_model.exe", extractor()),
    ]
}

fn xess() -> Vec<Value> {
    ["libxess.dll", "libxess_fg.dll", "libxell.dll"]
        .map(|name| write(&format!("bin/xess/{name}"), name))
        .to_vec()
}

fn model() -> Vec<Value> {
    vec![write("amdnr/dlssnr-amd/CC_SMALL_FP8.bin", MODEL)]
}

fn optiscaler() -> Vec<Value> {
    let ini = include_str!("../../../../../release/optiscaler/OptiScaler.ini");
    vec![
        write("optiscaler/OptiScaler.dll", "our OptiScaler"),
        write("optiscaler/OptiScaler.ini", ini),
        write("optiscaler/plugins/MFGUnlocker.asi", "unlocker"),
    ]
}

/// What `Get-Launch` puts into `$l.AmdNr`, with these fields changed.
fn amdnr(changes: &[(&str, &str)]) -> Value {
    let mut nr = json!({
        "Proxy": "winmm.dll", "MenuKey": "Home (default)", "Spoofing": "Off (Recommended)",
        "FgMode": "Off", "Count": "0", "DynamicMfg": "Off", "MfgTargetFps": "", "FgPacing": "Auto",
        "RayRegen": "Off", "RrPreRdna4": "Auto", "RrPathTraced": "Auto", "RrSkinSmooth": "Auto", "RrStability": "Auto",
        "Runtime": "Off", "Style": "Auto", "Placement": "Before upscaling (Faster)", "Passes": "1",
        "WorkingScale": "Auto", "FinalImage": "Off (Recommended)", "Intensity": "Auto", "Temporal": "0.65",
        "SkinProtect": "On", "SkinIndep": "On", "HaloGuard": "Auto", "Interleave": "Off", "ChainedHist": "Auto",
        "FastMode": "Auto", "DynamicRes": "Off", "Fsr4Fast": "Off (Stock)", "Rtgi": "Off", "Gi": "Off", "Look": "Off",
        "NeuralLight": "Auto", "OtterRR": "Off", "Upscaler": "fsr", "Fsr31": "False", "Gen": "RDNA3",
    });
    for (key, value) in changes {
        assert!(nr.get(key).is_some(), "{key}");
        nr[*key] = json!(value);
    }
    nr
}

fn opti(mode: &str, count: u32, upscaler: &str, fsr31: bool) -> Value {
    json!({ "Mode": mode, "Count": count, "Upscaler": upscaler, "Fsr31": fsr31 })
}

/// A start with this plan. More fields may be put into it.
fn prepare(env: &[(&str, &str)], opti: Value, amdnr: Value, answers: &[&str]) -> Value {
    let env: serde_json::Map<_, _> = env
        .iter()
        .map(|(k, v)| ((*k).to_owned(), json!(v)))
        .collect();
    json!({
        "op": "prepare", "gen": "RDNA3", "run": "play", "answers": answers,
        "plan": { "env": env, "game": { "frame_generation": "off" }, "opti": opti, "amdnr": amdnr },
    })
}

fn with(mut step: Value, key: &str, value: Value) -> Value {
    step[key] = value;
    step
}

/// A start with AMD-NR that has these fields.
fn nr(changes: &[(&str, &str)], answers: &[&str]) -> Value {
    prepare(
        &[("JAXE_UPSCALER", "fsr")],
        Value::Null,
        amdnr(changes),
        answers,
    )
}

fn nothing() -> Value {
    prepare(&[("JAXE_UPSCALER", "fsr")], Value::Null, Value::Null, &[])
}

const XEFG: [(&str, &str); 3] = [
    ("JAXE_UPSCALER", "fsr"),
    ("JAXE_XESS_FG", "3"),
    ("JAXE_XESS_FG_UNCAPPED", "1"),
];
const ANR: [(&str, &str); 3] = [
    ("JAXE_UPSCALER", "xess"),
    ("JAXE_FRAME_GENERATION", "3x"),
    ("JAXE_FRAME_GENERATOR", "dlss"),
];

fn anr_files() -> Value {
    write(
        "bin/OptiScaler/custom/Apex Neural Rendering FG/dlssg/nvngx_dlssg.dll",
        "anr",
    )
}

fn optiscaler_cases() -> Vec<Case> {
    let own = |fg: &str| {
        write(
            "bin/OptiScaler.ini",
            &format!(
                "[Spoofing]\r\nDxgi = auto ; x\r\nStreamlineSpoofing=FALSE\r\n[Libraries]\r\nXeSSPath=auto\r\n [FrameGen]\r\n{fg}\r\nN\u{fc}r=1"
            ),
        )
    };
    let xefg = |count| prepare(&XEFG, opti("xefg", count, "fsr", false), Value::Null, &[]);
    let anr = || prepare(&ANR, opti("anr", 3, "xess", true), Value::Null, &[]);
    let all = |fg: &str| {
        vec![
            own(fg),
            json!({ "op": "frames" }),
            xefg(3),
            anr(),
            nr(&[], &[]),
            nr(&[("Runtime", "Auto"), ("FgMode", "XeFG 4x")], &[]),
            nothing(),
            prepare(&[("JAXE_NATIVE_NR", "1")], Value::Null, Value::Null, &[]),
        ]
    };
    let owned = |name, list: &[&str]| {
        let steps = list.iter().flat_map(|fg| all(fg)).collect();
        case(
            name,
            vec![optiscaler(), xess(), suite(), vec![anr_files()], steps],
        )
    };
    vec![
        case(
            "a pick that needs OptiScaler, then another, then none",
            vec![
                optiscaler(),
                xess(),
                vec![
                    anr_files(),
                    xefg(3),
                    write("bin/xess/libxell.dll", "a newer one"),
                    prepare(&XEFG, opti("xefg", 4, "xess", true), Value::Null, &[]),
                    anr(),
                    write("bin/fsr/kept.dll", "x"),
                    nothing(),
                    nothing(),
                ],
            ],
        ),
        case(
            "an ini the player changed after a launcher wrote it stays",
            vec![
                optiscaler(),
                xess(),
                vec![
                    xefg(3),
                    write("bin/OptiScaler.ini", "[FrameGen]\nEnabled=true\n"),
                    nothing(),
                    xefg(3),
                ],
            ],
        ),
        case(
            "marks of all kinds",
            vec![vec![
                // For a DLL of the player's, which `jaxe.ps1` takes away: ends.rs.
                write("optiscaler/OptiScaler.dll", "our OptiScaler"),
                write("bin/dxgi.dll", "our OptiScaler"),
                write("bin/winmm.dll", "our OptiScaler"),
                write("bin/OptiScaler.ini", "x"),
                write(
                    "bin/OptiScaler.jaxe",
                    "2D711642B726B04401627CA9FBAC32F5C8530FB1903CC4DB02258717921A4881|dxgi.dll\r\n",
                ),
                nothing(),
                write("bin/OptiScaler.ini", "x"),
                write("bin/OptiScaler.jaxe", "0000|winmm.dll"),
                nothing(),
                write("bin/OptiScaler.jaxe", ""),
                nothing(),
                remove("bin/OptiScaler.ini"),
                write("bin/OptiScaler.jaxe", "0000"),
                nothing(),
            ]],
        ),
        owned(
            "the player's own OptiScaler that makes frames",
            &[
                "FGInput=nvngxfg\r\nFGOutput=auto",
                "enabled = TRUE ; on\r\n FGInput = Upscaler;x",
            ],
        ),
        owned(
            "the player's own OptiScaler without frames",
            &[
                "FGInput=auto",
                "Enabled=false\r\nFGInput=xefg",
                "FGInput=xefg\r\nFGOutput = NoFG",
                "FGInput=nofg",
            ],
        ),
        case(
            "an own OptiScaler is repaired once, or left alone",
            vec![vec![
                own("FGInput=auto"),
                json!({ "op": "repair", "fix": "off" }),
                json!({ "op": "repair", "fix": "On" }),
                json!({ "op": "repair", "fix": "On" }),
                write("bin/xess/libxess.dll", "x"),
                json!({ "op": "repair", "fix": "On" }),
                own("FGInput=nofg"),
                json!({ "op": "repair", "fix": "" }),
                write("bin/OptiScaler.jaxe", "x"),
                own("FGInput=nofg"),
                json!({ "op": "repair", "fix": "On" }),
            ]],
        ),
        case(
            "without OptiScaler in the install",
            vec![
                xess(),
                vec![
                    anr_files(),
                    xefg(4),
                    anr(),
                    with(anr(), "gen", json!("RDNA4")),
                    write("optiscaler/OptiScaler.dll", ""),
                    write("optiscaler/OptiScaler.ini", ""),
                    xefg(4),
                    remove("optiscaler"),
                    xefg(4),
                ],
            ],
        ),
        case(
            "the benchmark and Tune do not look for updates",
            vec![
                optiscaler(),
                xess(),
                vec![
                    write("bin/xess/xess-version.txt", "3.0.1\r\nx\r\n"),
                    with(xefg(3), "run", json!("bench")),
                    with(xefg(3), "run", json!("tune")),
                    xefg(3),
                    xefg(3),
                ],
            ],
        ),
    ]
}

fn missing_cases() -> Vec<Case> {
    let upscaler = [("JAXE_UPSCALER", "xess")];
    let both = [
        ("JAXE_UPSCALER", "xess"),
        ("JAXE_XESS_FG", "6"),
        ("JAXE_XESS_FG_UNCAPPED", "1"),
    ];
    let xefg = amdnr(&[("FgMode", "XeFG 6x"), ("Count", "6"), ("Upscaler", "xess")]);
    vec![
        case(
            "XeSS cannot be downloaded",
            vec![
                optiscaler(),
                suite(),
                vec![
                    offline(),
                    prepare(&upscaler, Value::Null, Value::Null, &[]),
                    prepare(&both, opti("xefg", 3, "xess", false), Value::Null, &[]),
                    prepare(&both, opti("anr", 3, "xess", false), Value::Null, &[]),
                    prepare(&both, Value::Null, xefg.clone(), &[]),
                    with(
                        prepare(&both, Value::Null, xefg.clone(), &[]),
                        "gen",
                        json!("RDNA4"),
                    ),
                    prepare(&XEFG[..2], Value::Null, Value::Null, &[]),
                ],
            ],
        ),
        case(
            "XeSS and ANR are downloaded when they are missing",
            vec![
                optiscaler(),
                vec![
                    write("bin/xess/libxess.dll", "the player's"),
                    prepare(&upscaler, Value::Null, Value::Null, &[]),
                    prepare(&ANR, opti("anr", 3, "xess", true), Value::Null, &[]),
                ],
            ],
        ),
        case(
            "the suite is only downloaded after a yes",
            vec![vec![
                nr(&[], &["No"]),
                // Closed without an answer, and without the launcher's window.
                nr(&[], &[]),
                with(nr(&[], &["No"]), "no_gui", json!(true)),
                with(nr(&[], &[]), "no_gui", json!(true)),
                prepare(&both, Value::Null, xefg.clone(), &["No"]),
                prepare(&XEFG, Value::Null, xefg.clone(), &["No"]),
                nr(&[("Rtgi", "High")], &["Yes"]),
                nothing(),
            ]],
        ),
        case(
            "the suite is also downloaded after a yes without the launcher's window",
            vec![vec![with(
                nr(&[("Runtime", "Auto")], &["Yes"]),
                "no_gui",
                json!(true),
            )]],
        ),
        case(
            "the suite cannot be downloaded",
            vec![vec![
                offline(),
                nr(&[("Runtime", "Auto")], &["Yes"]),
                write("amdnr/OptiScaler.dll", "half of it"),
                nr(&[("Runtime", "Auto")], &["Yes"]),
                nothing(),
            ]],
        ),
    ]
}

/// Every field of the Neural page and of frame generation, in every choice.
fn choice_cases() -> Vec<Case> {
    let mut plans: Vec<Value> = vec![];
    let ready = [
        ("Runtime", "Mochi (Direct D3D12 ACO)"),
        ("FgMode", "XeFG 4x"),
        ("RayRegen", "Auto"),
        ("Look", "Auto"),
        ("DynamicMfg", "On"),
    ];
    let mut add = |name: &str, value: &str| {
        let mut fields = ready.to_vec();
        fields.push((name, value));
        plans.push(nr(&fields, &[]));
    };
    let settings = Settings::read(&Document::parse(""));
    let rows: Vec<_> = settings
        .iter()
        .filter_map(|(key, _)| Some((key.strip_prefix("AmdNr")?, schema().choices(key))))
        .filter(|(name, choices)| {
            !choices.is_empty() && !["Enabled", "QuickNr", "QuickPreset"].contains(name)
        })
        .collect();
    assert!(rows.len() > 20, "{rows:?}");
    for (name, choices) in rows {
        choices.iter().for_each(|choice| add(name, choice));
        add(name, "");
        add(name, &choices.last().unwrap().to_uppercase());
    }
    let more: [(&str, &[&str]); 11] = [
        ("RayRegen", &["Off", "FSR-RR (4.1.2)", "WrongGPU-RR"]),
        ("RrPreRdna4", &["On", "Off"]),
        ("RrPathTraced", &["On", "Off"]),
        ("RrSkinSmooth", &["On", "Off"]),
        ("RrStability", &["Default", "Stable", "Responsive"]),
        ("FgMode", &["FSR-FG 2x", "XeFG 6x", "XeFG 12x", "xefg 2X"]),
        ("DynamicMfg", &["Off"]),
        ("MfgTargetFps", &["144", "144 fps"]),
        ("Upscaler", &["xess"]),
        ("Fsr31", &["True"]),
        ("OtterRR", &["On"]),
    ];
    for (name, choices) in more {
        choices.iter().for_each(|choice| add(name, choice));
    }
    for generation in ["RDNA2", "RDNA3.5", "RDNA4"] {
        for fast in ["Exact", "Lossy Experimental"] {
            plans.push(nr(&[("Gen", generation), ("Fsr4Fast", fast)], &[]));
        }
    }
    for extra in ["Rtgi", "Gi", "Look", "RayRegen"] {
        plans.push(nr(&[("FgMode", "XeFG 3x"), (extra, "High")], &[]));
    }
    // AMD-NR in place of the frame generation pick, with nothing else on.
    plans.push(nr(&[("FgMode", "XeFG 5x")], &[]));
    // The time for updates is not what this is about.
    let plans = plans
        .into_iter()
        .map(|p| with(p, "run", json!("tune")))
        .collect();
    let alternatives = vec![
        write("bin/LmxxfNrRuntime.dll", "x"),
        write("bin/LmxxfNrRuntime.pak", "x"),
        write("bin/neuralhub_host.dll", "x"),
        write("bin/dlssnr_on_amd_weights.bin", "x"),
    ];
    vec![case(
        "every choice",
        vec![suite(), mochi(), xess(), model(), alternatives, plans],
    )]
}

fn file_cases() -> Vec<Case> {
    let otter = |state| nr(&[("OtterRR", state)], &[]);
    vec![
        case(
            "changed, new and missing files beside the engine",
            vec![
                suite(),
                mochi(),
                model(),
                vec![
                    nr(&[("Runtime", "Auto")], &[]),
                    write("amdnr/OptiScaler.dll", "newer suite"),
                    write("amdnr/OptiScaler/notes.txt", "longer notes"),
                    write("amdnr/OptiScaler/denoiser.dll", "new denoiser"),
                    write("amdnr/dlssnr-amd/shaders/a.spv", "new shader"),
                    write("bin/dlssnr-amd/CC_SMALL_FP8.bin", "broken"),
                    write("bin/dlssnr-amd/mine.txt", "kept"),
                    remove("bin/FSR4Fast"),
                    nr(&[("Runtime", "Auto"), ("Proxy", "dxgi.dll")], &[]),
                    nr(&[("Proxy", "version.dll")], &[]),
                    nr(&[("Proxy", "../x.dll")], &[]),
                    nothing(),
                ],
            ],
        ),
        case(
            "from AMD-NR to OptiScaler and back",
            vec![
                suite(),
                optiscaler(),
                xess(),
                vec![
                    // From another slot, `jaxe.ps1` leaves the old proxy for good; see `ends.rs`.
                    nr(&[], &[]),
                    prepare(&XEFG, opti("xefg", 3, "fsr", false), Value::Null, &[]),
                    nr(&[("Proxy", "d3d12.dll")], &[]),
                    nothing(),
                ],
            ],
        ),
        case(
            "OtterRR is placed and taken out again",
            vec![
                suite(),
                vec![
                    otter("On"),
                    write("amdnr/otterrr/OptiScaler/plugins/OtterRR.asi", "otter"),
                    write("amdnr/otterrr/OtterRR.ini", "theirs"),
                    write("amdnr/otterrr/OtterRR/m/x.bin", "model"),
                    otter("On"),
                    write("bin/OtterRR.ini", "the player's"),
                    otter("On"),
                    otter("Off"),
                ],
            ],
        ),
        case(
            "the list of compared files",
            vec![
                suite(),
                vec![
                    json!({ "op": "sync" }),
                    json!({ "op": "sync" }),
                    write("bin/dlssnr-amd/shaders/a.spv", "old shadow"),
                    json!({ "op": "sync" }),
                    write("amdnr/.jaxe-sync-v1", "nonsense\nmore"),
                    json!({ "op": "sync" }),
                    remove("amdnr/FSR4Fast"),
                    remove("amdnr/dlssnr-amd"),
                    json!({ "op": "sync" }),
                ],
            ],
        ),
    ]
}

fn setup_cases() -> Vec<Case> {
    const SKIP: &str = "Play without neural rendering";
    const CHOOSE: &str = "Choose DLL...";
    const LAUNCHER: &str = "Download & open (76 MB)";
    let input = "{shared}/nvngx_dlssnr.dll";
    let auto = |answers: &[&str]| nr(&[("Runtime", "Auto"), ("Rtgi", "Low")], answers);
    let runtime = |name, answers: &[&str]| nr(&[("Runtime", name)], answers);
    let native = |answers: &[&str]| {
        prepare(
            &[("JAXE_NATIVE_NR", "1")],
            Value::Null,
            Value::Null,
            answers,
        )
    };
    let native_files = || {
        vec![
            write("bin/nr/vodka_nr.dll", "native dll"),
            write("bin/nr/dlssnr_extract_model.exe", native_extractor()),
            write("bin/nr/dlssnr-amd/aco/rdna3/d3d12_outer.nra", "3"),
            write("bin/nr/dlssnr-amd/aco/rdna4/d3d12_outer.nra", "4"),
        ]
    };
    vec![
        case(
            "nothing is there: the player skips, closes, or picks a file",
            vec![
                suite(),
                vec![
                    auto(&[""]),
                    auto(&[SKIP]),
                    // Asked only once.
                    auto(&[]),
                    runtime("Mochi (Direct D3D12 ACO)", &[CHOOSE, ""]),
                    auto(&[]),
                    runtime("lmxxf", &[SKIP]),
                    auto(&[SKIP]),
                    runtime("Mochi (Direct D3D12 ACO)", &[CHOOSE, "{shared}/wrong.dll"]),
                    runtime("Mochi (Direct D3D12 ACO)", &[CHOOSE, "{shared}/none.dll"]),
                    runtime("Mochi (Direct D3D12 ACO)", &[CHOOSE, input]),
                    auto(&[]),
                ],
            ],
        ),
        case(
            "nobody to ask",
            vec![
                suite(),
                vec![
                    with(auto(&[]), "no_gui", json!(true)),
                    with(native(&[]), "no_gui", json!(true)),
                ],
            ],
        ),
        case(
            "AMD-NR Launcher takes over",
            vec![
                suite(),
                vec![
                    running(true),
                    auto(&[LAUNCHER]),
                    running(false),
                    auto(&[LAUNCHER]),
                    remove("amdnr/opened"),
                    auto(&["Open AMD-NR Launcher"]),
                    runtime("Daniel NeuralHub", &["Open AMD-NR Launcher"]),
                    remove("amdnr/AMDNR-Launcher.exe"),
                    offline(),
                    auto(&[LAUNCHER]),
                ],
            ],
        ),
        case(
            "a model without the runtime",
            vec![
                suite(),
                model(),
                vec![
                    auto(&[SKIP]),
                    offline(),
                    runtime("Mochi (Direct D3D12 ACO)", &["Download Mochi (121 MB)"]),
                    json!({ "op": "online", "on": true }),
                    runtime("Mochi (Direct D3D12 ACO)", &["Download Mochi (121 MB)"]),
                ],
            ],
        ),
        case(
            "the player's DLL is found and the model made from it",
            vec![
                suite(),
                vec![
                    write("bin/dlss/nvngx_dlssnr.dll", INPUT),
                    write("bin/nvngx_dlssnr.dll", "another version"),
                    auto(&[SKIP]),
                    auto(&[]),
                    runtime("Mochi (Direct D3D12 ACO)", &["Download Mochi (121 MB)"]),
                    remove("amdnr/dlssnr-amd/CC_SMALL_FP8.bin"),
                    remove("bin/dlssnr-amd"),
                    remove("amdnr/dlssnr-amd/CC_SILVER_AARDWOLD.bin"),
                    auto(&[]),
                ],
            ],
        ),
        Case {
            // The one difference is what its extractor says.
            packages: Packages {
                input: "refused",
                ..packages().with("nvngx_dlssnr.dll", b"refused".to_vec())
            },
            ..case(
                "no model can be made",
                vec![
                    suite(),
                    mochi(),
                    vec![
                        write("bin/dlss/nvngx_dlssnr.dll", "refused"),
                        auto(&[CHOOSE, input]),
                        auto(&[SKIP]),
                    ],
                    native_files(),
                    vec![native(&[CHOOSE, input]), native(&[SKIP]), native(&[])],
                ],
            )
        },
        case(
            "models of AMD-NR Launcher and of other folders",
            vec![
                suite(),
                mochi(),
                vec![
                    write("other/dlssnr-amd/CC_SMALL_FP8.bin", MODEL),
                    write("other/dlssnr-amd/CC_SMALL_FP8_OPTIMIZED.bin", "optimized"),
                    write(
                        "other/dlssnr-amd/CC_A_OPTIMIZED_B/CC_SILVER_AARDWOLD_OPTIMIZED_INT4.bin",
                        "deep",
                    ),
                    write("other/dlssnr-amd/CC_A/CC_SMALL_FP8.bin", "not optimized"),
                    write("other/dlssnr-amd/x.bin", "no model"),
                    write("other/dlssnr-amd/a.spv", "shader"),
                    write("other/game.exe", "program"),
                    record("0.json", "{ half"),
                    record(
                        "1.json",
                        "\u{ef}\u{bb}\u{bf}{\"exeDirectory\":\"{root}/other\"}",
                    ),
                    record("2.json", "{\"ExeDirectory\":\"relative/dir\"}"),
                    auto(&[]),
                ],
            ],
        ),
        case(
            "other runtimes, whole and half",
            vec![
                suite(),
                vec![
                    write("bin/LmxxfNrRuntime.dll", "x"),
                    runtime("lmxxf", &[SKIP]),
                    write("bin/LmxxfNrRuntime.pak", ""),
                    runtime("LMXXF", &[SKIP]),
                    write("bin/LmxxfNrRuntime.pak", "x"),
                    runtime("lmxxf", &[]),
                    auto(&[]),
                    write("bin/hub/a/neuralhub_host.dll", "x"),
                    runtime("Daniel NeuralHub", &[SKIP]),
                    write("bin/hub/a/data/nvngx_dlssnr.dll", "x"),
                    runtime("Daniel NeuralHub", &[]),
                    remove("bin/hub"),
                    write("bin/hub/a/b/neuralhub_host.dll", "too deep"),
                    write("bin/dlssnr_on_amd_weights.bin", "x"),
                    runtime("Daniel NeuralHub", &[""]),
                    runtime("Something else", &[""]),
                ],
            ],
        ),
        case(
            "native Mochi downloads its runtime and takes a model that is there",
            vec![vec![
                native(&[SKIP]),
                native(&[]),
                write(
                    "amdnr/dlssnr-amd/CC_SMALL_FP8.bin",
                    &MODEL[..MODEL.len() - 1],
                ),
                native(&[]),
                write("bin/dlssnr-amd/CC_SILVER_AARDWOLD.bin", MODEL),
                offline(),
                native(&["Download Native Mochi (119 MB)"]),
                json!({ "op": "online", "on": true }),
                native(&["Download Native Mochi (119 MB)"]),
                native(&[]),
                with(native(&[]), "run", json!("tune")),
            ]],
        ),
        case(
            "native Mochi makes its model from the player's DLL",
            vec![
                native_files(),
                vec![
                    native(&[""]),
                    native(&[CHOOSE, "{shared}/wrong.dll"]),
                    native(&[CHOOSE, input]),
                    remove("bin/nr/dlssnr-amd/CC_SILVER_AARDWOLD.bin"),
                    write("bin/nvngx_dlssnr.dll", INPUT),
                    native(&[]),
                    write("bin/nr/vodka_nr.dll", "changed"),
                    native(&["Download Native Mochi (119 MB)"]),
                ],
            ],
        ),
    ]
}

/// `NRMODEL1` packs that are cut short or do not add up.
fn model_cases() -> Vec<Case> {
    let bytes = |s: &str| s.to_owned();
    let mut steps = vec![];
    let mut broken: Vec<String> = [7, 12, 16, 20, 30, 37, 40]
        .map(|n| bytes(&MODEL[..n]))
        .to_vec();
    broken.push(MODEL.replace("NRMODEL1", "NRMODEL2"));
    broken.push(MODEL.to_owned() + "x");
    for (at, value) in [
        (8, '\0'),
        (12, '\u{1}'),
        (16, '\0'),
        (19, '\u{1}'),
        (21, '\u{24}'),
        (21, '\u{26}'),
        (28, '\u{80}'),
        (29, '\u{5}'),
        (29, '\0'),
        (36, '\u{ff}'),
    ] {
        let mut model: Vec<char> = MODEL.chars().collect();
        model[at] = value;
        broken.push(model.into_iter().collect());
    }
    for model in broken.iter().map(String::as_str).chain([MODEL]) {
        steps.push(write("bin/nr/dlssnr-amd/CC_SMALL_FP8.bin", model));
        steps.push(prepare(
            &[("JAXE_NATIVE_NR", "1")],
            Value::Null,
            Value::Null,
            &[""],
        ));
    }
    vec![case("models that are not whole", vec![steps])]
}

fn package_cases() -> Vec<Case> {
    let transfer = |id: &str, state: &str| json!({ "op": "transfer", "id": id, "state": state });
    let old = |version: &str| write("amdnr/amdnr-version.txt", &format!("{version}\r\nOLD\r\n"));
    let mut stamps = vec![];
    for (id, path) in [
        ("suite", "amdnr/amdnr-version.txt"),
        ("mochi", "amdnr/mochi-version.txt"),
        ("launcher", "amdnr/launcher-version.txt"),
        ("xess", "bin/xess/xess-version.txt"),
        (
            "anr",
            "bin/OptiScaler/custom/Apex Neural Rendering FG/anr-version.txt",
        ),
    ] {
        stamps.push(op("newer", id));
        for text in [
            "0.1.1",
            "0.1.1\r\n\r\n",
            "0.1.1\r\nX\r\n",
            "0.1",
            "0.1.1.0\r\nX",
            "0.3.5.8.31\r\n",
            "0.3.5.8.31\nX",
            "0.3.5.8.32\r\n",
            "0.3.5.8.32\r\nX",
            "0.3.5.8.32.1\r\nX",
            "0.3.5.8.4\r\nX",
            "0.3.5.143",
            "0.3.5.144\r\nX",
            "3.0.2",
            "3.0.2\r\nlegacy",
            "3.0.10\r\nX",
            "2.9\r\nX",
            "V.B20\r\nX",
            "V.B19",
            "V.B21\r\nX",
            "v.b20\r\n",
            "",
            "\r\n",
            " 0.1.1",
            "0.1.1 ",
            "0..1",
            "garbage\r\nX",
            "1.0-beta\r\nX",
            "\u{ef}\u{bb}\u{bf}0.1.0\r\nX",
        ] {
            stamps.push(write(path, text));
            stamps.push(op("newer", id));
        }
    }
    vec![
        case("which receipts are older", vec![stamps]),
        case(
            "packages over what is there keep the player's files",
            vec![
                suite(),
                vec![
                    write(
                        "amdnr/dlssnr-amd/CC_SILVER_AARDWOLD.bin",
                        "the player's model",
                    ),
                    write("amdnr/mine.txt", "kept"),
                    write("amdnr/.jaxe-sync-v1", "a|1|2\n"),
                    op("request", "suite"),
                    op("request", "mochi"),
                    op("request", "suite"),
                    op("request", "launcher"),
                    op("request", "xess"),
                    op("request", "xess"),
                    write(
                        "bin/OptiScaler/custom/Apex Neural Rendering FG/dlssg/nr_fg.ini",
                        "the player's",
                    ),
                    op("request", "anr"),
                    remove("bin/OptiScaler/custom/Apex Neural Rendering FG/dlssg/nr_fg.ini"),
                    op("request", "anr"),
                    running(true),
                    remove("amdnr/OptiScaler.dll"),
                    op("request", "suite"),
                    running(false),
                    offline(),
                    op("request", "suite"),
                ],
            ],
        ),
        Case {
            packages: packages()
                .with(
                    "suite.zip",
                    zip(&[("OptiScaler.dll", ""), ("OptiScaler.ini", "x")]),
                )
                .with("mochi.zip", b"no zip".to_vec())
                .with(
                    "xess.zip",
                    zip(&[
                        ("bin/libxess.dll", "x"),
                        ("bin/libxess_fg.dll", "x"),
                        ("bin/libxell.dll", "x"),
                    ]),
                )
                .with("anr.zip", zip(&[("dlssg/nvngx_dlssg.dll", "x")]))
                .with("launcher.exe", vec![]),
            ..case(
                "packages that are not as they should be change nothing",
                vec![
                    suite(),
                    ["suite", "mochi", "xess", "anr", "launcher"]
                        .map(|id| op("request", id))
                        .to_vec(),
                ],
            )
        },
        case(
            "an update comes in the background",
            vec![
                suite(),
                vec![
                    op("update", "suite"),
                    old("0.3.5.8.31"),
                    op("update", "suite"),
                    op("update", "suite"),
                    transfer("suite", "Transferred"),
                    running(true),
                    op("update", "suite"),
                    op("update", "suite"),
                    running(false),
                    op("update", "suite"),
                    op("update", "suite"),
                ],
            ],
        ),
        case(
            "an update that fails is left alone for a while",
            vec![
                suite(),
                vec![
                    old("0.3.5.8.30"),
                    op("update", "suite"),
                    transfer("suite", "Error"),
                    op("update", "suite"),
                    op("update", "suite"),
                    json!({ "op": "age", "path": ".jaxe-packages/suite.attempt", "hours": 11 }),
                    op("update", "suite"),
                    json!({ "op": "age", "path": ".jaxe-packages/suite.attempt", "hours": 13 }),
                    op("update", "suite"),
                    json!({ "op": "transfer", "id": "suite", "state": "Transferred", "url": "https://example.com/old.zip" }),
                    op("update", "suite"),
                    write(".jaxe-packages/suite.attempt", "of another version"),
                    op("update", "suite"),
                    // What the player asks for takes its place.
                    op("request", "suite"),
                    write(".jaxe-packages/mochi.pkg", "x"),
                    op("request", "mochi"),
                ],
            ],
        ),
        case(
            "a download that is wrong is fetched again",
            vec![
                suite(),
                vec![
                    old("0.3.5.8.30"),
                    write(".jaxe-packages/suite.pkg", "cut short"),
                    op("update", "suite"),
                    op("update", "suite"),
                ],
            ],
        ),
        case(
            "a start brings in what it uses",
            vec![
                suite(),
                mochi(),
                xess(),
                model(),
                vec![
                    old("0.3.5.8.30"),
                    write("amdnr/mochi-version.txt", "0.1.0\r\n"),
                    write("amdnr/launcher-version.txt", "0.3.5.1\r\n"),
                    write("bin/xess/xess-version.txt", "3.0.1\r\n"),
                    nr(&[], &[]),
                    write("amdnr/AMDNR-Launcher.exe", "old"),
                    nr(
                        &[
                            ("Runtime", "Mochi (Direct D3D12 ACO)"),
                            ("FgMode", "XeFG 3x"),
                        ],
                        &[],
                    ),
                    transfer("suite", "Transferred"),
                    transfer("mochi", "Transferred"),
                    transfer("launcher", "Transferred"),
                    nr(&[("Runtime", "Auto")], &[]),
                    write("bin/LmxxfNrRuntime.dll", "x"),
                    write("bin/LmxxfNrRuntime.pak", "x"),
                    write("amdnr/mochi-version.txt", "0.1.0\r\n"),
                    nr(&[("Runtime", "Auto")], &[]),
                ],
            ],
        ),
    ]
}

/// `bin\` as it was when this launcher was killed, and what a start without OptiScaler may leave of it. `jaxe.ps1` cleans
/// it up the same way; only files that nothing loads, with names it does not know, are left out here.
pub fn left_by_a_kill(states: Vec<(Files, Vec<Files>)>) {
    let (mut steps, mut all) = (vec![], vec![]);
    for (mut files, good) in states {
        files.retain(|name, _| !name.contains("jaxe-part") && !is_companion(name));
        if all.iter().any(|(seen, _)| *seen == files) {
            continue;
        }
        steps.push(remove("bin"));
        for (name, content) in &files {
            let text: String = content.iter().map(|b| *b as char).collect();
            steps.push(write(&format!("bin/{name}"), &text));
        }
        steps.push(nothing());
        all.push((files, good));
    }
    assert!(all.len() > 20, "{}", all.len());
    const NAME: &str = "what a launcher that was killed left";
    let results = compare(&[case(NAME, vec![steps])]);
    let ends = results[NAME].iter().filter(|r| r["files"].is_object());
    let mut count = 0;
    for (result, (files, good)) in ends.zip(&all) {
        let left = result["files"].as_object().unwrap().keys();
        let left: Vec<_> = left
            .map(|name| name.strip_prefix("bin/").unwrap())
            .collect();
        let is_good = good.iter().any(|g| left.iter().eq(g.keys()));
        assert!(is_good, "{:?} leaves {left:?}", files.keys());
        count += 1;
    }
    assert_eq!(count, all.len());
}

#[test]
fn both_launchers_do_the_same() {
    let cases: Vec<_> = [
        optiscaler_cases(),
        missing_cases(),
        choice_cases(),
        file_cases(),
        setup_cases(),
        model_cases(),
        package_cases(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let results = compare(&cases);
    // The comparison must have seen what it is about, not two sides that both did nothing.
    let text = |name: &str| json!(results[name]).to_string();
    assert!(text("every choice").contains("MOCHI X3"));
    assert!(text("the player's DLL is found and the model made from it").contains("NRMODEL1"));
    assert!(text("an update comes in the background").contains("suite runtime"));
    assert!(text("AMD-NR Launcher takes over").contains("amdnr/opened"));
}
