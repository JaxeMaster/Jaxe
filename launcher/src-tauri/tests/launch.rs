//! What a launch uses, compared with the PowerShell launcher: these tests run the real `Get-Launch` of
//! `release/jaxe.ps1` (through `tools/launch.ps1`) and `launch::plan` over the same PCs, installs and settings, and
//! compare everything that comes out.
//!
//! They need PowerShell: `JAXE_PWSH`, `pwsh` or `powershell.exe`. Without one they fail rather than pass untested.

#[path = "launch/cases.rs"]
mod cases;
#[path = "launch/pcs.rs"]
mod pcs;
#[path = "launch/rooms.rs"]
mod rooms;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use jaxe_launcher::ctx::Ctx;
use jaxe_launcher::hardware::Hardware;
use jaxe_launcher::ini::Document;
use jaxe_launcher::launch::{self, Plan, Run, Surroundings, engine, intel};
use jaxe_launcher::pairs::Pairs;
use jaxe_launcher::schema::schema;
use jaxe_launcher::settings::Settings;
use jaxe_launcher::testing::script;
use regex::Regex;
use serde_json::{Value, json};

use cases::Case;
use rooms::{Room, Rooms};

/// Between the parts of a result, and inside a part.
const FIELD: char = '\u{1e}';
const PART: char = '\u{1f}';
const FIELDS: [&str; 21] = [
    "engine",
    "lens effects",
    "env",
    "cmd",
    "game",
    "summary",
    "opti",
    "amdnr",
    "release",
    "first dred",
    "capture once",
    "cpu policy",
    "flicker engine",
    "nvidia mesh available",
    "lighting available",
    "lighting default",
    "lighting conflicts",
    "bench",
    "trial",
    "preview",
    "dry run",
];

type Fields = Vec<String>;

/// Settings that change nothing about a plan, and why. The test fails for one that is missing here and for one that
/// does change something.
const WITHOUT_EFFECT: &[(&str, &[&str])] = &[
    (
        "the launcher's own window and habits",
        &[
            "AutoHideHelp",
            "CheckUpdatesOnPlay",
            "CrashReports",
            "CrashSeen",
            "DiscordPresence",
            "Language",
            "ShaderOptSeen",
            "Shortcut",
            "ShowUltraPill",
            "UiScale",
        ],
    ),
    (
        "add-ons, which are files put in place before the start",
        &[
            "AddAutoUpdate",
            "AddContractor",
            "AddEmotes",
            "AddGarage",
            "AddHustling",
            "AddLeonida",
            "AddPandaMart",
            "AddProne",
            "AddProtagonist",
            "AddSpotify",
            "AddViceNet",
            "FixOwnOpti",
        ],
    ),
    (
        "Start-Game adds them, and the preview shows them",
        &["CacheDir", "Intro"],
    ),
    (
        "the shadow test before a start",
        &["FlickerProtection", "FlickerSaved"],
    ),
    (
        "hidden: Get-Launch takes both as Off",
        &["AmdNrOtterRR", "AmdNrRayRegen"],
    ),
    (
        "without a use in jaxe.ps1",
        &["AmdNrQuickPt", "AmdNrQuickRr", "RayTracing"],
    ),
];

fn json_pc(pc: &Hardware) -> Value {
    let layout = pc.cpu_layout.as_ref();
    let layout = layout.map(|c| {
        [
            c.cores,
            c.threads,
            c.fast,
            c.fast_threads,
            c.classes,
            c.middle,
        ]
    });
    json!({
        "gpu": pc.gpu,
        "gen": launch::profile::generation(pc.generation),
        "amd": pc.is_amd,
        "driver": pc.driver,
        "vram": pc.vram_gb,
        "classicVram": pc.classic_vram_gb,
        "ram": pc.ram_gb,
        "threads": pc.threads,
        "cpu": pc.cpu,
        "vendor": pc.cpu_vendor,
        "layout": layout,
    })
}

/// Runs the PowerShell launcher's functions over the cases, in several processes. The first line of each is the table
/// of Intel's processors.
fn powershell(
    dir: &Path,
    rooms: &Rooms,
    pcs: &[Hardware],
    cases: &[Case],
) -> (String, Vec<String>) {
    let defaults: Vec<_> = defaults().iter().map(|(k, v)| json!([k, v])).collect();
    let head = json!({
        "rooms": rooms.list.iter().map(Room::json).collect::<Vec<_>>(),
        "machines": pcs.iter().map(json_pc).collect::<Vec<_>>(),
        "defaults": defaults,
    });
    let processes = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 8));
    let each = cases.len().div_ceil(processes);
    let answers: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = cases
            .chunks(each)
            .enumerate()
            .map(|(n, chunk)| {
                let lines = chunk.iter().map(|case| case.json().to_string());
                let text = [head.to_string()]
                    .into_iter()
                    .chain(lines)
                    .collect::<Vec<_>>();
                let [given, out] = ["cases", "out"].map(|name| dir.join(format!("{name}-{n}")));
                fs::write(&given, text.join("\n")).unwrap();
                scope.spawn(move || {
                    let [given, to] = [&given, &out].map(|path| path.to_str().unwrap());
                    script("launch.ps1", &["-Cases", given, "-Out", to]);
                    fs::read_to_string(&out).unwrap()
                })
            })
            .collect();
        runs.into_iter().map(|run| run.join().unwrap()).collect()
    });
    let mut results = Vec::new();
    let mut intel = String::new();
    for answer in answers {
        let (first, rest) = answer.split_once('\n').unwrap();
        first.clone_into(&mut intel);
        results.extend(rest.split('\n').map(str::to_owned));
    }
    (intel, results)
}

fn defaults() -> Settings {
    Settings::read(&Document::parse(""))
}

fn table(pairs: &Pairs) -> String {
    let list: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    list.join(&PART.to_string())
}

fn sorted(pairs: &Pairs) -> String {
    let mut list: Vec<_> = pairs.iter().collect();
    list.sort_by_key(|(name, _)| name.replace('_', " "));
    table(&list.into_iter().collect())
}

fn boolean(value: bool) -> String {
    if value { "True" } else { "False" }.to_owned()
}

fn join(list: &[String]) -> String {
    list.join(&PART.to_string())
}

/// This launcher's answer in the same form.
fn here(ctx: &Ctx, pcs: &[Hardware], case: &Case) -> Fields {
    let mut settings = defaults();
    for (key, value) in &case.settings {
        settings.set(key, value);
    }
    let pc = &pcs[case.pc];
    let around = Surroundings {
        screen: case.screen,
        hdr: case.hdr,
        rust_log: !case.rust_log.is_empty(),
        adapter: case.updated.map(|pc| pcs[pc].clone()),
    };
    let plan = launch::plan_in(ctx, pc, &settings, case.run, case.menus, &around);
    let program = engine::select(&ctx.install, pc, &settings, case.run);
    let lens = engine::can_use_lens_effects(&ctx.install, pc, &settings, case.run);
    let (preview, dry) = if case.preview {
        let mut arguments = vec!["run".to_owned()];
        arguments.extend(plan.cmd.iter().cloned());
        (
            launch::preview_lines(ctx, pc, &settings, &plan, &program, &arguments),
            launch::dry_run_in(ctx, pc, &settings, &around),
        )
    } else {
        (vec![], vec![])
    };
    let Plan {
        env,
        cmd,
        game,
        summary,
        opti,
        amdnr,
        release,
        first_dred,
        capture_once,
        cpu_policy,
        flicker_engine,
        nvidia_mesh_available,
        lighting_available,
        lighting_default,
        lighting_conflicts,
        bench,
        // For the window only: `jaxe.ps1` has nothing like it to compare with.
        suited: _,
    } = plan;
    let opti = opti.map(|o| {
        let count = o.count.to_string();
        [o.mode, count, o.upscaler, boolean(o.fsr31)].join("|")
    });
    let trial = bench.as_ref().and_then(|bench| bench.trial.as_ref());
    let trial = trial.map(|trial| {
        let number = |n: Option<f64>| n.map(|n| n.to_string()).unwrap_or_default();
        let (fps, low) = (trial.first.map(|f| f.0), trial.first.map(|f| f.1));
        join(&[trial.key.clone(), number(fps), number(low)])
    });
    let bench = bench.map(|bench| if bench.custom { "custom" } else { "1" });
    vec![
        program.to_str().unwrap().to_owned(),
        boolean(lens),
        table(&env),
        join(&cmd),
        sorted(&game),
        summary,
        opti.unwrap_or_default(),
        amdnr.as_ref().map(table).unwrap_or_default(),
        release,
        boolean(first_dred),
        boolean(capture_once),
        cpu_policy,
        flicker_engine,
        boolean(nvidia_mesh_available),
        boolean(lighting_available),
        boolean(lighting_default),
        join(&lighting_conflicts),
        bench.unwrap_or_default().to_owned(),
        trial.unwrap_or_default(),
        join(&preview),
        join(&dry),
    ]
}

/// The names of new folders differ each time.
fn without_names(text: &str) -> String {
    static NAMES: OnceLock<Regex> = OnceLock::new();
    let names =
        NAMES.get_or_init(|| Regex::new(r"(bench-)\d{8}-\d{6}|(bench-data.)[0-9a-f]{32}").unwrap());
    names.replace_all(text, "${1}${2}<new>").into_owned()
}

/// This launcher does not have Native Mochi: its switch is never there, and the summary always says the same about it.
fn without_native_mochi(text: &str) -> String {
    static SUMMARY: OnceLock<Regex> = OnceLock::new();
    let summary = SUMMARY.get_or_init(|| {
        let pattern = r", Native Mochi (?:unavailable \(needs [^)]+\)|needs FSR or XeSS|\([^)]+\))";
        Regex::new(pattern).unwrap()
    });
    // The preview of either says that it ignores one of the player's own.
    let lines = text
        .split(PART)
        .filter(|line| !line.contains("JAXE_NATIVE_NR=") || line.starts_with("[ignored] "));
    let lines = lines.collect::<Vec<_>>().join(&PART.to_string());
    summary
        .replace_all(&lines, ", Native Mochi unavailable")
        .into_owned()
}

/// The first line that is different, `None` when there is none.
fn difference(name: &str, there: &str, here: &str) -> Option<String> {
    let (there, here) = (without_names(there), without_names(here));
    if there == here {
        return None;
    }
    let (a, b): (Vec<_>, Vec<_>) = (there.split(PART).collect(), here.split(PART).collect());
    let at = (0..a.len().max(b.len())).find(|n| a.get(*n) != b.get(*n))?;
    let line = |list: &[&str]| {
        list.get(at)
            .map_or("nothing".to_owned(), |l| format!("{l:?}"))
    };
    Some(format!(
        "{name}, line {at}: jaxe.ps1 has {}, here is {}",
        line(&a),
        line(&b)
    ))
}

#[test]
fn every_plan_is_the_one_of_the_powershell_launcher() {
    let pcs = pcs::all();
    let rooms = rooms::make(&pcs[0]);
    let mut cases = cases::all(&pcs);
    for case in &mut cases {
        if let Some(game) = rooms.list[case.room].game() {
            let game = game.to_str().unwrap().to_owned();
            case.settings.push(("GameDir".to_owned(), game));
        }
    }
    assert!(cases.len() > 15_000, "{} cases", cases.len());
    let dir = rooms.list[0].game().unwrap_or_else(std::env::temp_dir);
    let dir = dir.join(format!("jaxe-launch-cases-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (intel, answers) = powershell(&dir, &rooms, &pcs, &cases);
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(answers.len(), cases.len());
    let mut ctxs: HashMap<(usize, String), Arc<Ctx>> = HashMap::new();
    let mut results: BTreeMap<&str, Fields> = BTreeMap::new();
    let mut different = Vec::new();
    for (case, answer) in cases.iter().zip(&answers) {
        let room = &rooms.list[case.room];
        let ctx = ctxs
            .entry((case.room, format!("{:?}", case.options)))
            .or_insert_with(|| room.ctx(&case.options));
        let parts: Vec<&str> = answer.split(FIELD).collect();
        if parts[0] != "plan" {
            different.push(format!("{}: jaxe.ps1 fails: {}", case.name, parts[2]));
            continue;
        }
        // What the quick neural setup changes.
        let quick_neural = parts[1];
        let there: Fields = parts[2..]
            .iter()
            .map(|part| without_native_mochi(part))
            .collect();
        assert_eq!(there.len(), FIELDS.len(), "{answer}");
        let here = here(ctx, &pcs, case);
        for ((name, there), here) in FIELDS.iter().zip(&there).zip(&here) {
            // jaxe.ps1 notes a route of the tester's own in its copy of the settings, which Start-Game does not see
            // while the quick neural setup is on. Here the run always counts as one of the tester's own.
            if *name == "bench"
                && case.room == cases::TITLE
                && !quick_neural.is_empty()
                && here == "custom"
            {
                continue;
            }
            if let Some(line) = difference(name, there, here) {
                let gpu = &pcs[case.pc].gpu;
                different.push(format!(
                    "{} on {gpu}: {line}, with {:?}",
                    case.name, case.settings
                ));
                break;
            }
        }
        results.insert(&case.name, there);
    }
    let first: Vec<&String> = different.iter().take(8).collect();
    assert!(
        different.is_empty(),
        "{} of {} plans differ:\n{first:#?}",
        different.len(),
        cases.len()
    );

    assert_eq!(names(&intel), names(&intel_here()));
    every_setting_was_seen(&results);
    every_branch_was_seen(&cases, &answers);
}

fn intel_here() -> String {
    let model = |m: intel::Model| {
        format!(
            "{} {} {} {} {}",
            m.name, m.fast, m.efficient, m.low_power, m.threads
        )
    };
    join(&intel::names().map(model).collect::<Vec<_>>())
}

fn names(list: &str) -> BTreeSet<&str> {
    list.split(PART).collect()
}

/// Each setting changed a plan somewhere, or is one of those known not to.
fn every_setting_was_seen(results: &BTreeMap<&str, Fields>) {
    let mut seen = BTreeSet::new();
    let mut tried = BTreeSet::new();
    for (name, fields) in results {
        let mut parts = name.splitn(4, '/');
        let (Some("each"), Some(base), Some(pc), Some(own)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let key = own.split('=').next().unwrap();
        tried.insert(key);
        if *fields != results[format!("each/{base}/{pc}").as_str()] {
            seen.insert(key);
        }
    }
    let known: BTreeSet<&str> = WITHOUT_EFFECT
        .iter()
        .flat_map(|(_, keys)| *keys)
        .copied()
        .collect();
    let without: BTreeSet<&str> = tried.difference(&seen).copied().collect();
    assert_eq!(without, known, "left: changed nothing, right: known to");
    let all: BTreeSet<&str> = schema().defaults.iter().map(|(k, _)| k.as_str()).collect();
    let untried: Vec<_> = all.difference(&tried).copied().collect();
    assert_eq!(
        untried,
        ["Extra", "GameDir", "TesterKey"],
        "tried elsewhere, or never read"
    );
}

/// The rare parts of a plan came up, so that a change of the cases cannot empty the test unnoticed.
fn every_branch_was_seen(cases: &[Case], answers: &[String]) {
    let count = |text: &str| {
        answers
            .iter()
            .filter(|answer| answer.contains(text))
            .count()
    };
    for text in [
        "Radeon lighting (ignored JAXE_",
        "Radeon lighting unavailable",
        "PS5 Pro requires the newest engine",
        "TAA kept on (frame gen)",
        ", Native Mochi unavailable (needs",
        ", Native Mochi (",
        "[ignored] JAXE_NATIVE_NR=",
        "Ryzen on",
        "Ryzen off",
        "overridden",
        "Intel Core on",
        "Intel hybrid on",
        "multiplayer compatibility file is missing",
        "setup failed",
        "native (TAA off)",
        "Anti-Lag 2 OFF",
        "BENCHMARK RUN",
        "JAXE_REPLAY_SCENE=1",
        "JAXE_NVIDIA_MESH_GUARD=1",
        "JAXE_RX6000_GATHER_OPT=1",
        "JAXE_RX7000_AUTO=1",
        "JAXE_FULL_SIZE_REFLECTIONS=1",
        "newest-rx6000",
        "--card-budget",
        "[ignored] ",
        "[overridden] ",
        "[advanced] ",
        "AMD-NR (",
        " (lighter)  |  ",
        "RX 400/500 (lighter)  |  Series S, 1080p, FSR Performance",
        "RX 400/500 (lighter)  |  Series S, 720p, FSR Performance",
        "RX 400/500 (lighter)  |  Series X",
        "JAXE_POLARIS_AUTO=1",
        "JAXE_POLARIS_AUTO=0",
        "JAXE_POLARIS_AUTO=Off",
        "JAXE_GPU_PROFILE_SHOWN=Legacy",
        "JAXE_GPU_PROFILE_SHOWN=RX 400/500",
    ] {
        assert!(count(text) > 0, "no plan has: {text}");
    }
    // Tune tells its steps apart by these, as in `Invoke-Tune`.
    for (_, answer) in cases
        .iter()
        .zip(answers)
        .filter(|(case, _)| case.run == Run::Tune)
    {
        for name in [
            "fsr_version",
            "upscaler_mode",
            "lod_scale",
            "grass_lod",
            "small_cull_threshold",
        ] {
            assert!(answer.contains(&format!("{PART}{name}=")), "no {name}");
        }
    }
    let of = |run: Run| cases.iter().filter(|case| case.run == run).count();
    assert!(of(Run::Tune) > 50 && of(Run::Bench { custom: true }) > 50);
}
