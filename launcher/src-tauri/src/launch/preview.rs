//! What a launch uses, as text: before a start, for the log, and to copy for a report.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::pairs::Pairs;
use crate::reports::protect_secrets;
use crate::settings::Settings;
use crate::{saves, title};

use super::plan::{read_switches, text};
use super::{Plan, Run, Surroundings, engine, plan_in, profile, surroundings};

/// `Get-LaunchPreview -Resolved` for what is about to start: `plan` with its environment complete, and the engine's
/// arguments.
pub fn preview_lines(
    ctx: &Ctx,
    _: &Hardware,
    settings: &Settings,
    plan: &Plan,
    engine: &Path,
    arguments: &[String],
) -> Vec<String> {
    // Windows has no variable without a value.
    let env = plan.env.iter().filter(|(_, value)| !value.is_empty());
    lines(ctx, settings, plan, &env.collect(), engine, arguments)
}

/// `-PreviewLaunch`: what Play would use, without starting or changing anything.
pub fn dry_run_lines(ctx: &Ctx, settings: &Settings) -> Vec<String> {
    let around = surroundings(ctx, settings);
    dry_run_in(ctx, &ctx.machine.for_rules(settings), settings, &around)
}

/// `Get-LaunchPreview` without a plan.
pub fn dry_run_in(
    ctx: &Ctx,
    hardware: &Hardware,
    settings: &Settings,
    around: &Surroundings,
) -> Vec<String> {
    let plan = plan_in(ctx, hardware, settings, Run::Play, None, around);
    let root = &ctx.install.root;
    let skips = settings.is("Intro", "Skip");
    let (folder, game) = game(ctx, settings);
    let mut env = Pairs::from_iter([
        ("JAXE_DATA_DIR", text(&saves::data_root(ctx))),
        ("JAXE_CACHE_DIR", text(&ctx.install.cache(settings))),
        ("JAXE_GAME_DIR", text(&folder)),
        ("JAXE_LAUNCHER_DIR", text(root)),
    ]);
    if skips {
        let save = root.join("bench").join("save");
        env.set("JAXE_STARTUP_PROFILE", text(&save));
    }
    for (name, value) in plan.env.iter() {
        env.set(name, value);
    }
    let game = format!("\"{}\"", text(&game));
    let mut arguments = vec!["run".to_owned(), game, "--execute".to_owned()];
    arguments.extend(plan.cmd.iter().cloned());
    arguments.push("--".to_owned());
    if skips {
        arguments.push("-skipToIIS".to_owned());
    }
    let engine = engine::select(&ctx.install, hardware, settings, Run::Play);
    let mut lines = lines(ctx, settings, &plan, &env, &engine, &arguments);
    lines.insert(
        0,
        "Dry run. Package fallbacks and connected devices are resolved during Play.".to_owned(),
    );
    lines
}

/// The game's folder and its program; without a game there the folder is both.
fn game(ctx: &Ctx, settings: &Settings) -> (PathBuf, PathBuf) {
    match title::current(&ctx.install, settings) {
        Some((dir, title)) => (dir.clone(), dir.join(title.exe)),
        None => (
            settings.get("GameDir").into(),
            settings.get("GameDir").into(),
        ),
    }
}

fn lines(
    ctx: &Ctx,
    settings: &Settings,
    plan: &Plan,
    env: &Pairs,
    engine: &Path,
    arguments: &[String],
) -> Vec<String> {
    let (_, game) = game(ctx, settings);
    let hash = if game.is_file() {
        files::sha256(&game).unwrap_or_else(|_| "unreadable".to_owned())
    } else {
        "missing".to_owned()
    };
    let mut lines = vec![
        format!("Save profile  {}", saves::identity_name(ctx)),
        format!("Engine  {}", text(engine)),
        format!("Game SHA-256  {hash}"),
        format!("Command  {}", arguments.join(" ")),
        plan.summary.clone(),
        String::new(),
        "Game settings".to_owned(),
    ];
    let game = sorted(plan.game.iter().map(|(key, _)| key));
    lines.extend(
        game.iter()
            .map(|key| format!("{key} = {}", plan.game.text(key))),
    );
    lines.extend([String::new(), "Engine switches".to_owned()]);

    let own = read_switches(settings.get("Extra"));
    for name in sorted(env.iter().chain(own.iter()).map(|(name, _)| name)) {
        if name.eq_ignore_ascii_case("JAXE_SAVE_IDENTITIES") {
            continue;
        }
        let origin = match (own.get(&name), env.get(&name)) {
            (None, _) => "launcher",
            (_, None) => "ignored",
            (Some(own), Some(value)) if own == value => "advanced",
            _ => "overridden",
        };
        let line = protect_secrets(&format!("{name}={}", env.text(&name)));
        lines.push(format!("[{origin}] {line}"));
    }
    lines
}

/// `Sort-Object -Unique` for names of letters, digits and `_`, which come in the other order there.
fn sorted<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let order = |a: &String, b: &String| -> Ordering {
        let key = |name: &str| name.to_ascii_lowercase().replace('_', " ");
        key(a).cmp(&key(b))
    };
    let mut names: Vec<String> = names.map(str::to_owned).collect();
    names.sort_by(order);
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// The text of *Copy Launch Info*. In English, for whoever reads the report.
pub fn launch_info(ctx: &Ctx) -> String {
    let settings = ctx.settings();
    let hw = ctx.machine.for_rules(&settings);
    let plan = super::plan(ctx, &hw, &settings, Run::Preview, None);
    let s = |key: &str| settings.get(key);
    let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let memory = if hw.vram_gb > 0 && hw.classic_vram_gb.is_none_or(|gb| gb == 0) {
        format!("{} GB", hw.vram_gb)
    } else {
        "unknown".to_owned()
    };
    let size = if settings.is("Ultrawide", "Off") {
        s("Resolution")
    } else {
        s("Ultrawide")
    };
    let mut lines = vec![
        format!("jaxe launch info ({now})"),
        format!("GPU: {} ({})", hw.gpu, profile::generation(hw.generation)),
        crate::hardware::rebar_report(ctx),
        format!("VRAM: {memory}"),
        format!("RAM: {} GB, CPU threads: {}", hw.ram_gb, hw.threads),
        format!(
            "Profile: {} (setting: {})",
            profile::profile(&hw, &settings),
            s("Profile")
        ),
        format!("Resolution: {size}"),
        format!(
            "Upscaler: {}, quality: {}",
            s("Upscaler"),
            s("UpscaleQuality")
        ),
        format!(
            "Frame rate: {}, frame generation: {}",
            s("FrameRate"),
            s("FrameGen")
        ),
        format!("Launch summary: {}", plan.summary),
        "JAXE_* switches:".to_owned(),
    ];
    lines.extend(
        plan.env
            .iter()
            .filter(|(name, _)| name.starts_with("JAXE_"))
            .map(|(name, value)| format!("  {name}={value}")),
    );
    if !s("Extra").is_empty() {
        lines.push(format!("Advanced switches: {}", s("Extra")));
    }
    protect_secrets(&lines.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};

    const KEY: &str = "jxt_0123456789abcdef0123";

    fn test(name: &str, extra: &str) -> Test {
        let test = testing::ctx(name);
        test.ctx
            .change(&[("TesterKey", KEY), ("Extra", extra)])
            .unwrap();
        test
    }

    #[test]
    fn the_copied_text_has_the_pc_the_picks_and_the_switches() {
        let test = test("launch-info", "JAXE_FEED_DIRECT=0;RUST_LOG=trace");
        test.machine.set(Hardware {
            gpu: "AMD Radeon RX 9070 XT".to_owned(),
            generation: crate::hardware::Gen::Rdna4,
            is_amd: true,
            vram_gb: 16,
            ram_gb: 32,
            threads: 16,
            ..Hardware::default()
        });
        test.ctx
            .change(&[("Resolution", "1440p"), ("Ultrawide", "Off")])
            .unwrap();
        let text = launch_info(&test);
        let has = |line: &str| assert!(text.split("\r\n").any(|l| l == line), "{line} in {text}");
        assert!(text.starts_with("jaxe launch info (2"));
        has("GPU: AMD Radeon RX 9070 XT (RDNA4)");
        has("VRAM: 16 GB");
        has("RAM: 32 GB, CPU threads: 16");
        has("Resolution: 1440p");
        has("JAXE_* switches:");
        has("  JAXE_FEED_DIRECT=0");
        assert!(!text.contains("  RUST_LOG=") && !text.contains(KEY));
    }

    #[test]
    fn a_capped_reading_of_the_memory_is_not_told_as_its_size() {
        let test = test("launch-memory", "");
        let mut capped = Hardware {
            vram_gb: 16,
            classic_vram_gb: Some(4),
            ..Hardware::default()
        };
        test.ctx.change(&[("ProfileRules", "Classic")]).unwrap();
        test.machine.set(capped.clone());
        assert!(launch_info(&test).contains("VRAM: unknown"));
        capped.classic_vram_gb = None;
        test.machine.set(capped);
        assert!(launch_info(&test).contains("VRAM: 16 GB"));
    }

    #[test]
    fn a_dry_run_changes_nothing_and_never_names_the_tester_key() {
        let test = test("launch-dry", "JAXE_FEED_DIRECT=0");
        let files = || {
            let mut all: Vec<_> = walk(test.dir());
            all.sort();
            all
        };
        let before = files();
        let lines = dry_run_lines(&test, &test.settings());
        assert!(lines[0].starts_with("Dry run. ") && lines.contains(&"Engine switches".to_owned()));
        assert!(
            lines.contains(&"[advanced] JAXE_FEED_DIRECT=0".to_owned()),
            "{lines:?}"
        );
        assert!(!lines.join("\n").contains(KEY));
        assert_eq!(files(), before);
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        entries
            .flat_map(|path| {
                if path.is_dir() {
                    walk(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    }
}
