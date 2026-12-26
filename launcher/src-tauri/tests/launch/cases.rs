//! The settings the plans are made for, on which PC and in which install.

use jaxe_launcher::cli::Options;
use jaxe_launcher::hardware::Hardware;
use jaxe_launcher::hardware::Screen;
use jaxe_launcher::launch::{Menus, Run};
use jaxe_launcher::schema::schema;
use serde_json::{Value, json};

use super::pcs;

/// The installs, see `rooms.rs`.
pub const PLAIN: usize = 0;
pub const RX6000: usize = 1;
pub const OLD: usize = 2;
pub const TITLE: usize = 3;
/// With a `cpu-balance.json` each.
pub const BALANCED: std::ops::Range<usize> = 4..11;

pub const SCREEN: Screen = Screen {
    width: 2560,
    height: 1440,
};

#[derive(Clone)]
pub struct Case {
    /// To find a case again, and which ones belong together.
    pub name: String,
    pub room: usize,
    pub pc: usize,
    /// The adapter the engine named, under the Classic rules.
    pub updated: Option<usize>,
    pub run: Run,
    pub menus: Option<Menus>,
    pub screen: Screen,
    pub hdr: bool,
    pub rust_log: &'static str,
    pub options: Options,
    pub settings: Vec<(String, String)>,
    /// Also the text of the preview.
    pub preview: bool,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            name: String::new(),
            room: PLAIN,
            pc: 0,
            updated: None,
            run: Run::Preview,
            menus: None,
            screen: SCREEN,
            hdr: false,
            rust_log: "",
            options: Options::default(),
            settings: vec![],
            preview: false,
        }
    }
}

impl Case {
    fn with(mut self, settings: &[(&str, &str)]) -> Self {
        let own = settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
        self.settings.extend(own);
        self
    }

    pub fn json(&self) -> Value {
        let Options {
            irradiance_limit,
            rx6700_test,
            mesh_guard_test,
            mesh_lane_test,
            default_theme: _,
            no_gui: _,
        } = self.options;
        let options = [
            (irradiance_limit, "limit"),
            (rx6700_test, "rx6700"),
            (mesh_guard_test, "guard"),
            (mesh_lane_test, "lane"),
        ];
        let options: Vec<&str> = options
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, n)| *n)
            .collect();
        json!({
            "room": self.room,
            "machine": self.pc,
            "updated": self.updated,
            "play": self.run == Run::Play,
            "bench": match self.run {
                Run::Bench { custom: false } => "1",
                Run::Bench { custom: true } => "custom",
                _ => "",
            },
            "menus": self.menus.map(|m| [m.vise, m.kerosene]),
            "screen": [self.screen.width, self.screen.height],
            "hdr": self.hdr,
            "rustLog": self.rust_log,
            "options": options,
            "settings": self.settings,
            "preview": self.preview,
        })
    }
}

/// Settings that others depend on, switched on together so that those can show what they do.
const EVERYTHING: &[(&str, &str)] = &[
    ("LensEffects", "Custom"),
    ("FwOn", "On"),
    ("AmdNrEnabled", "On"),
    ("AmdNrRuntime", "Auto"),
    ("FrameGen", "FSR 2x"),
    ("Kerosene", "On"),
    ("ModMenu", "On"),
    ("Hdr", "On"),
    ("Overlay", "On"),
    ("Multiplayer", "On"),
    ("AntiLag", "On"),
    ("SmoothOnce", "6"),
];

/// For the neural settings, which a plain pick of a frame generation would overrule.
const NEURAL: &[(&str, &str)] = &[("AmdNrQuickNr", "On"), ("AmdNrEnabled", "On")];

/// Every choice of every row, one at a time over the bases, on the five PCs of `pcs::EVERY`. `each/<base>/<pc>` is
/// the base itself, `each/<base>/<pc>/<key>=<value>` a choice.
fn each_choice(cases: &mut Vec<Case>) {
    let own = ["Extra", "GameDir", "TesterKey"];
    let keys: Vec<&str> = schema().defaults.iter().map(|(k, _)| k.as_str()).collect();
    for (base, settings) in [&[][..], EVERYTHING, NEURAL].into_iter().enumerate() {
        for pc in pcs::EVERY {
            let start = Case {
                name: format!("each/{base}/{pc}"),
                room: if pc == 2 { RX6000 } else { PLAIN },
                pc,
                run: if base == 0 { Run::Preview } else { Run::Play },
                ..Case::default()
            }
            .with(settings);
            let keys = keys.iter().filter(|key| !own.contains(key));
            for key in keys.filter(|key| base < 2 || key.starts_with("AmdNr")) {
                let hidden = hidden_values(key);
                let choices = schema().choices(key).iter().map(String::as_str);
                for value in choices.chain(hidden.iter().copied()) {
                    let mut case = start.clone().with(&[(key, value)]);
                    case.name = format!("{}/{key}={value}", start.name);
                    cases.push(case);
                }
            }
            cases.push(start);
        }
    }
}

/// Values of settings without a row, and ones a row does not list.
fn hidden_values(key: &str) -> &'static [&'static str] {
    match key {
        "Profile" => &["RX 9000", "RX 7000", "RX 6000", "Other", "Ultra", "Auto"],
        "Ultrawide" => &[
            "Auto (this monitor)",
            "2560x1080 (21:9)",
            "3440x1440 (21:9)",
            "3840x1600 (21:9)",
            "5120x2160 (21:9)",
            "3840x1080 (32:9)",
            "5120x1440 (32:9)",
        ],
        "SmoothOnce" => &["", "0", "6", "7"],
        "StreamBudget" => &["1650", "1650 MB", "0 MB", "1650 mb", "MB"],
        "ShowUltraPill" | "CheckUpdatesOnPlay" => &["On", "Off"],
        "Shortcut" | "CrashSeen" | "ShaderOptSeen" | "FlickerSaved" => &["1"],
        "CacheDir" => &["/somewhere/else"],
        "RayTracing" => &["Profile", "Off", "High"],
        "FlickerProtection" => &["Auto", "Off", "Aggressive"],
        "AmdNrRayRegen" => &["Off", "FSR-RR (Native)"],
        "AmdNrOtterRR" | "AmdNrQuickRr" | "AmdNrQuickPt" => &["On", "Off"],
        "AmdNrRrPreRdna4" | "AmdNrRrPathTraced" | "AmdNrRrSkinSmooth" | "AmdNrRrStability" => {
            &["Auto", "On", "Off"]
        }
        _ => &[],
    }
}

/// Values nobody picks: files of other versions, or edited by hand.
fn odd_values(cases: &mut Vec<Case>) {
    let odd = [
        "", "garbage", "on", "OFF ", "★ high", "3", "-1", "Custom", "100 %",
    ];
    for (n, (key, default)) in schema().defaults.iter().enumerate() {
        if ["Extra", "GameDir", "TesterKey"].contains(&key.as_str()) {
            continue;
        }
        let upper = default.to_uppercase();
        for (m, value) in odd.into_iter().chain([upper.as_str()]).enumerate() {
            let case = Case {
                name: format!("odd/{key}={value}"),
                pc: pcs::EVERY[(n + m) % 5],
                run: Run::Play,
                ..Case::default()
            };
            let base = if m % 2 == 0 { EVERYTHING } else { &[] };
            cases.push(case.with(base).with(&[(key, value)]));
        }
    }
}

/// Every PC with the settings as they come, with the older rules, and as a benchmark.
fn every_pc(cases: &mut Vec<Case>, pcs: &[Hardware]) {
    for (pc, hardware) in pcs.iter().enumerate() {
        let case = Case {
            name: format!("pc/{pc} {} {}", hardware.gpu, hardware.cpu),
            pc,
            ..Case::default()
        };
        cases.push(case.clone());
        // The Intel processors only differ in the balancing.
        if pc < 200 {
            let classic = case.clone().with(&[("ProfileRules", "Classic")]);
            cases.push(classic.clone());
            for updated in [0, 1, 2, 4, pcs::POLARIS.start] {
                cases.push(Case {
                    updated: Some(updated),
                    ..classic.clone()
                });
            }
            for room in [RX6000, OLD] {
                for engine in ["Auto", "Newest", "RX 6000 build"] {
                    let case = Case {
                        room,
                        run: Run::Play,
                        ..case.clone()
                    };
                    cases.push(case.with(&[("Engine", engine), ("LensEffects", "Soft")]));
                }
            }
            for custom in [false, true] {
                cases.push(Case {
                    run: Run::Bench { custom },
                    ..case.clone()
                });
            }
        }
    }
}

fn screens(cases: &mut Vec<Case>) {
    let sizes = [
        (0, 1080),
        (1280, 720),
        (1366, 768),
        (1600, 900),
        (1664, 936),
        (1680, 1050),
        (1920, 1080),
        (1920, 1200),
        (1919, 1079),
        (2560, 1080),
        (2560, 1440),
        (2560, 1600),
        (2879, 1620),
        (2880, 1800),
        (2881, 1621),
        (3440, 1440),
        (3839, 2159),
        (3840, 1080),
        (3840, 1600),
        (3840, 2160),
        (5120, 1440),
        (5120, 2160),
        (7680, 4320),
        (1080, 1920),
        (2000, 1080),
        (1998, 1080),
    ];
    for (width, height) in sizes {
        for pc in [0, 2, 3, 4, 13, 18, 23, 26, 27, 29] {
            for rules in ["Updated", "Classic"] {
                for (size, wide) in [("Profile", "Off"), ("Monitor", "Auto (this monitor)")] {
                    let case = Case {
                        name: format!("screen/{width}x{height}/{pc}"),
                        pc,
                        screen: Screen { width, height },
                        hdr: width % 3 == 0,
                        ..Case::default()
                    };
                    cases.push(case.with(&[
                        ("ProfileRules", rules),
                        ("Resolution", size),
                        ("Ultrawide", wide),
                        ("Hdr", "Auto"),
                    ]));
                }
            }
        }
    }
}

/// What the player wrote under Advanced switches, among it switches the launcher keeps for itself.
const EXTRAS: &[&str] = &[
    "JAXE_RADEON_LIGHTING=1",
    "JAXE_RADEON_LIGHTING=1;JAXE_ASYNC_COMPUTE=1;JAXE_GI_NORMALS=0;JAXE_ALIAS_SHARE=0",
    "JAXE_RADEON_LIGHTING=1;JAXE_FAST_COMPUTE_SHADERS=All",
    "JAXE_RADEON_LIGHTING=1;JAXE_FAST_COMPUTE_SHADERS=x, 34fb51b8a0312e82 ,y",
    "JAXE_RADEON_LIGHTING=1;JAXE_FAST_COMPUTE_SHADERS=b1317a69b11072be;JAXE_LOG=debug",
    "JAXE_RADEON_LIGHTING=1;JAXE_SHADER_REPLACE=C:\\shaders",
    "JAXE_RADEON_LIGHTING=0",
    "JAXE_SHADER_REPLACE=C:\\shaders",
    "JAXE_CPU_BALANCED=1",
    "JAXE_CPU_BALANCED=0",
    "JAXE_CPU_BALANCED=1;JAXE_SUBRENDER_WORKERS=3;JAXE_PRELOAD_CPU=1;JAXE_RECORD_PRIORITY=1",
    "JAXE_SUBRENDER_WORKERS=3;JAXE_PRELOAD_THREADS=2;JAXE_APU_WORKERS=2;JAXE_TITLE_PRIO_CLAMP=0",
    "JAXE_SUBRENDER_WORKERS=5",
    "JAXE_SUBMIT_AHEAD=0",
    "JAXE_HELPER_PRIORITY=above;JAXE_SUBMIT_AHEAD_PRIORITY=above;JAXE_SUBRENDER_ORDER=1;JAXE_TITLE_PRIO_CLAMP=Normal",
    "JAXE_RX6000_RENDER_AUTO=0;JAXE_RX7000_AUTO=Off",
    "JAXE_RX6000_LIVE_LANES=0;JAXE_RX7000_AUTO=1",
    "JAXE_NVIDIA_MESH_GUARD=0",
    "JAXE_STRICT_SHADERS=1;JAXE_NVIDIA_MESH_GUARD=1",
    "JAXE_DRIVE_BENCH=1",
    "JAXE_D3D12_DRED=0",
    "JAXE_D3D12_DRED=Off",
    "JAXE_D3D12_DRED=",
    "JAXE_D3D12_DRED=1;JAXE_COOP=host;JAXE_NATIVE_NR=pre,100,0",
    "JAXE_RT=off",
    "JAXE_RT=Off;JAXE_ALIAS_SHARE=1",
    "JAXE_IRRADIANCE_GUARD=1",
    "JAXE_ASYNC_COMPUTE=0",
    "JAXE_LIGHTING_TAA=1",
    "JAXE_FULL_SIZE_REFLECTIONS=1",
    "JAXE_MEMORY_AUTO=0",
    "JAXE_MEMORY_AUTO= off ;JAXE_STREAM_AUTO=1",
    "JAXE_STREAM_AUTO=1;JAXE_VRAM_RECLAIM=1",
    "JAXE_VRAM_RECLAIM=1",
    "JAXE_STREAM_FLOOR_MB=1000;JAXE_STREAM_KEEP_TOTAL=0",
    "JAXE_CARD_BUDGET_MB=7000",
    "JAXE_CARD_BUDGET_MB=7000 MB",
    "JAXE_ANTILAG2=0",
    "JAXE_ANTILAG2=1",
    "JAXE_ANTILAG2=",
    "JAXE_DRIVE_CAMERA=0",
    "JAXE_XESS_FG=2",
    "JAXE_XESS_FG=4;JAXE_FRAME_GENERATION=",
    "JAXE_FRAME_GENERATION=2x;JAXE_FRAME_GENERATOR=FSR",
    "JAXE_FRAME_GENERATION=4x",
    "JAXE_UPSCALER=off",
    " apu_workers=2 ; dsp_thread=1;; Jaxe_Something=a b=c ;NOT_OURS=1;JAXE_BAD-NAME=1;JAXE_TWICE=1;JAXE_TWICE=2",
    "JAXE_LOG=",
    "JAXE_NO_MODS=0;JAXE_DOF=on",
    "JAXE_POLARIS_AUTO=0",
    "JAXE_GPU_PROFILE_SHOWN=stale;JAXE_POLARIS_AUTO=1",
];

fn advanced_switches(cases: &mut Vec<Case>) {
    for extra in EXTRAS {
        // 26: Polaris. 32 and later: other processors and little memory.
        for pc in [0, 1, 2, 4, 7, 16, 18, 26, 33, 39, 66] {
            for (room, run) in [
                (PLAIN, Run::Preview),
                (RX6000, Run::Play),
                (OLD, Run::Play),
                (PLAIN, Run::Bench { custom: false }),
            ] {
                let case = Case {
                    name: format!("extra/{pc}/{room}/{extra}"),
                    room,
                    pc,
                    run,
                    rust_log: if pc == 7 { "info" } else { "" },
                    ..Case::default()
                };
                let quick = if pc % 3 == 1 { "Native Mochi" } else { "Off" };
                let settings = [
                    ("Extra", *extra),
                    ("AmdNrQuickNr", quick),
                    ("AntiLag", "On"),
                ];
                cases.push(case.with(&settings));
            }
        }
    }
}

/// The automatic profile of an RX 400 or 500: what turns it on and off, and two readings of the hardware that do not
/// agree on the card.
fn polaris(cases: &mut Vec<Case>) {
    let extras = [
        "",
        "JAXE_POLARIS_AUTO=0",
        "JAXE_POLARIS_AUTO=off",
        "JAXE_POLARIS_AUTO=Off",
        "JAXE_POLARIS_AUTO=OFF",
        "JAXE_POLARIS_AUTO=1",
        "JAXE_POLARIS_AUTO=",
        "JAXE_POLARIS_AUTO=false",
        "JAXE_POLARIS_AUTO=00",
        " jaxe_polaris_auto= 0 ",
        "JAXE_POLARIS_AUTO=1;JAXE_POLARIS_AUTO=0",
        "JAXE_POLARIS_AUTO=0;JAXE_POLARIS_AUTO=on",
    ];
    let readings = [
        ("Updated", None),
        ("Classic", None),
        ("Classic", Some(0)),
        ("Classic", Some(pcs::POLARIS.start)),
        ("Classic", Some(pcs::POLARIS.end - 2)),
        ("Classic", Some(pcs::POLARIS.end - 1)),
    ];
    for pc in pcs::POLARIS.chain([0, 4]) {
        for extra in extras {
            for (rules, updated) in readings {
                for (profile, console, size) in [
                    ("Auto", "Profile", "Profile"),
                    ("auto", "Series X", "Monitor"),
                    ("Other", "Profile", "Profile"),
                    ("RX 6000", "Profile", "1440p"),
                ] {
                    let case = Case {
                        name: format!("polaris/{pc}/{updated:?}/{profile}/{extra}"),
                        pc,
                        updated,
                        ..Case::default()
                    };
                    cases.push(case.with(&[
                        ("Extra", extra),
                        ("ProfileRules", rules),
                        ("Profile", profile),
                        ("Console", console),
                        ("Resolution", size),
                    ]));
                }
            }
        }
    }
}

fn runs(cases: &mut Vec<Case>) {
    let menus = [
        None,
        Some((true, true)),
        Some((false, true)),
        Some((true, false)),
        Some((false, false)),
    ];
    for menus in menus {
        for (room, online, mods) in [
            (PLAIN, "On", "On"),
            (RX6000, "On", "On"),
            (PLAIN, "Off", "On"),
            (PLAIN, "Off", "Off"),
        ] {
            let case = Case {
                name: format!("menus/{menus:?}/{room}/{online}/{mods}"),
                room,
                run: Run::Play,
                menus: menus.map(|(vise, kerosene)| Menus { vise, kerosene }),
                ..Case::default()
            };
            cases.push(case.with(&[
                ("ModMenu", "On"),
                ("Kerosene", "On"),
                ("Multiplayer", online),
                ("Mods", mods),
            ]));
        }
    }
    for flags in 1..16 {
        let on = |bit| flags & bit != 0;
        let options = Options {
            irradiance_limit: on(1),
            rx6700_test: on(2),
            mesh_guard_test: on(4),
            mesh_lane_test: on(8),
            default_theme: false,
            no_gui: false,
        };
        for pc in [0, 1, 2, 4, 13] {
            for run in [Run::Play, Run::Bench { custom: false }] {
                let case = Case {
                    name: format!("options/{flags}/{pc}"),
                    room: if pc == 2 { RX6000 } else { PLAIN },
                    pc,
                    run,
                    options: options.clone(),
                    ..Case::default()
                };
                cases.push(case.clone());
                cases.push(case.with(&[
                    ("Extra", "JAXE_RADEON_LIGHTING=1"),
                    ("D_reflection_quality", "ultra"),
                ]));
            }
        }
    }
    for room in (TITLE..TITLE + 1).chain(BALANCED) {
        for run in [
            Run::Preview,
            Run::Play,
            Run::Tune,
            Run::Bench { custom: false },
            Run::Bench { custom: true },
        ] {
            for extra in ["", "JAXE_CPU_BALANCED=1", "JAXE_X=1"] {
                for threads in ["Auto", "Max"] {
                    let case = Case {
                        name: format!("runs/{room}/{run:?}/{extra}"),
                        room,
                        run,
                        ..Case::default()
                    };
                    cases.push(case.with(&[
                        ("Extra", extra),
                        ("CompileThreads", threads),
                        ("CrashData", "Next game"),
                        ("SmoothOnce", "6"),
                    ]));
                }
            }
        }
    }
}

/// xorshift64*, so that a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % sides
    }

    fn pick<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.roll(list.len())]
    }
}

fn random(cases: &mut Vec<Case>, pcs: usize, count: usize) {
    let mut dice = Dice(0x6A61_7865);
    let rows: Vec<(&str, &[String])> = schema()
        .defaults
        .iter()
        .map(|(key, _)| (key.as_str(), schema().choices(key)))
        .filter(|(key, choices)| choices.len() > 1 && *key != "Extra")
        .collect();
    for n in 0..count {
        let mut settings: Vec<(String, String)> = Vec::new();
        let changed = 1 + dice.roll(60);
        for _ in 0..changed {
            let (key, choices) = dice.pick(&rows);
            let value = &choices[dice.roll(choices.len())];
            settings.push((key.to_owned(), value.clone()));
        }
        if dice.roll(3) == 0 {
            settings.push(("Extra".to_owned(), dice.pick(EXTRAS).to_owned()));
        }
        if dice.roll(4) == 0 {
            let wide = hidden_values("Ultrawide");
            settings.push(("Ultrawide".to_owned(), dice.pick(wide).to_owned()));
        }
        let widths = [
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
            (3440, 1440),
            (1600, 900),
        ];
        let (width, height) = dice.pick(&widths);
        // Mostly the graphics cards, now and then any PC.
        let pc = if dice.roll(3) == 0 { pcs } else { 100.min(pcs) };
        cases.push(Case {
            name: format!("random/{n}"),
            room: dice.pick(&[PLAIN, PLAIN, RX6000, OLD, TITLE]),
            pc: dice.roll(pc),
            run: dice.pick(&[
                Run::Preview,
                Run::Play,
                Run::Play,
                Run::Tune,
                Run::Bench { custom: false },
            ]),
            screen: Screen { width, height },
            hdr: dice.roll(2) == 0,
            rust_log: dice.pick(&["", "", "debug"]),
            settings,
            ..Case::default()
        });
    }
}

pub fn all(pcs: &[Hardware]) -> Vec<Case> {
    let mut cases = Vec::new();
    each_choice(&mut cases);
    odd_values(&mut cases);
    every_pc(&mut cases, pcs);
    screens(&mut cases);
    advanced_switches(&mut cases);
    polaris(&mut cases);
    runs(&mut cases);
    random(&mut cases, pcs.len(), 3000);
    // Only Play is shown as text.
    for case in &mut cases {
        case.preview = case.room == TITLE && !case.run.is_bench();
    }
    cases
}
