//! `Start-Game`: everything between the press of Play and the running engine, in the order of `jaxe.ps1`.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, LazyLock};

use chrono::{Local, TimeDelta};
use regex::Regex;

use crate::addons::Prepared;
use crate::cli::Options;
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::hardware::engine::{FLARE, knows};
use crate::launch::policy::has_radeon_lighting;
use crate::launch::{self, Plan, Run};
use crate::schema::schema;
use crate::settings::Settings;
use crate::text;
use crate::title::Title;
use crate::ui::{Done, Kind, Stop, Ui};
use crate::{addons, files, fixes, neural, saves, shaders};

use super::command::{Launch, arguments, environment, has};
use super::recovery::{self, Recovery};
use super::sync::{self, sync};
use super::{follow, irradiance, pads, recipe, use_engine};

/// How `Start-Game` is asked to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct How {
    pub run: Run,
    /// `-Review`: shows what starts and asks first.
    pub review: bool,
    /// `-Replay`: with the settings of the last Play.
    pub replay: bool,
    /// `-TuneInput`: the file with the scripted input.
    pub input: Option<PathBuf>,
    /// `Backup-LaunchSave` is still to run, until it did without an error. Not for the later steps of a Tune: only three
    /// backups are kept, so its starts alone would push out every one from before it.
    pub backup: Cell<bool>,
}

impl How {
    pub fn new(run: Run) -> Self {
        Self {
            run,
            review: false,
            replay: false,
            input: None,
            backup: Cell::new(true),
        }
    }

    /// A step of Tune with its scripted input. `backup`: no step before it copied the saves.
    pub fn tune(input: PathBuf, backup: bool) -> Self {
        Self {
            input: Some(input),
            backup: Cell::new(backup),
            ..Self::new(Run::Tune)
        }
    }

    pub(super) fn is_tune(&self) -> bool {
        self.run == Run::Tune
    }

    /// The player plays: no step of Tune and no benchmark.
    pub(super) fn is_play(&self) -> bool {
        !self.is_tune() && !self.run.is_bench()
    }
}

/// A started engine.
pub struct Started {
    pub child: Child,
    /// `run-<stamp>.log.err`.
    pub log: PathBuf,
    /// The folder a benchmark writes to, `$benchDir`.
    pub bench: Option<PathBuf>,
    pub(super) recovery: Option<Recovery>,
}

/// `Start-Game`. `None` when the player chose not to start. Play goes through the action `start.play`; Tune and the
/// benchmark call this and keep the child themselves. Their settings need not be the saved ones; Play takes over what is
/// saved until it starts.
pub fn start(ctx: &Arc<Ctx>, ui: &dyn Ui, settings: &Settings, how: &How) -> Done<Option<Started>> {
    match prepare(ctx, ui, settings, how)? {
        Some(launch) => ctx.game.lend(ctx, how.run, || launch.go(ctx, ui)).map(Some),
        None => Ok(None),
    }
}

/// Everything before the process.
pub fn prepare(
    ctx: &Arc<Ctx>,
    ui: &dyn Ui,
    settings: &Settings,
    how: &How,
) -> Done<Option<Launch>> {
    let Some(basis) = Basis::new(ctx, ui, settings, how)? else {
        return Ok(None);
    };
    let menus = Some(basis.addons.menus);
    let plan = launch::plan(ctx, &basis.hardware, &basis.settings, how.run, menus);
    basis.launch(ctx, ui, how, plan)
}

/// What the plan of a start depends on.
pub(super) struct Basis {
    pub engine: PathBuf,
    /// The game's folder.
    pub dir: PathBuf,
    pub title: Title,
    pub settings: Settings,
    pub hardware: Hardware,
    pub addons: Prepared,
    pub engine_hash: String,
    pub recovery: Option<Recovery>,
    /// The settings F10 changed that `jaxe.ini` could not take.
    pub unsaved: Vec<&'static str>,
}

impl Basis {
    /// The checks, the engine and the add-ons.
    fn new(ctx: &Arc<Ctx>, ui: &dyn Ui, settings: &Settings, how: &How) -> Done<Option<Self>> {
        let install = &ctx.install;
        let mut settings = settings.clone();
        if how.is_play() && ctx.store.known().is_none() {
            // The defaults would be written over what the player changed in F10.
            return Err(text!("app.unreadable").into());
        }
        check_profile(ctx, &settings, how)?;
        let mut hardware = ctx.machine.for_rules(&settings);
        if how.replay {
            if ctx.options.no_gui || !how.is_play() || newer(&install.engine()).is_file() {
                return Err(text!("start.playFirst").into());
            }
            settings = recipe::restore(ctx, &settings, &hardware)?;
        }
        if ctx.options.rx6700_test && !how.run.is_bench() {
            if let Some(problem) = ctx.machine.test_problem() {
                return Err(problem.into());
            }
            for (key, value) in only_now(&ctx.options) {
                settings.set(key, value);
            }
        }
        let engine = use_engine(ctx, ui, &hardware, &settings, how.run)?;
        let is_newest = engine == install.engine();
        if is_test(ctx) && !is_newest {
            return Err(text!("start.testEngine").into());
        }
        let Some((dir, title)) = follow::ready_with(ctx, ui, &settings, &engine)? else {
            return Ok(None);
        };
        if !ctx.options.no_gui {
            // Play can be faster than the next look at the game: the run before belongs into the history first.
            follow::look(ctx);
        }
        finish_update(&engine)?;
        let addons = addons::prepare_run(ctx, ui, &settings, how.run.is_bench())?;
        if !how.is_tune() {
            shaders::initialize_cache(ctx, ui)?;
        }
        let mut unsaved = vec![];
        if how.is_play() && !how.replay {
            (settings, unsaved) = after_f10(ctx, &settings);
            check_profile(ctx, &settings, how)?;
            hardware = ctx.machine.for_rules(&settings);
        }
        let engine_hash = files::sha256(&engine).unwrap_or_else(|_| "unknown".to_owned());
        let can_recover =
            how.is_play() && !how.replay && !ctx.options.no_gui && is_newest && !is_test(ctx);
        let recovery = can_recover
            .then(|| recovery::look(ctx, ui, &settings, &hardware, &engine, &engine_hash))
            .flatten();
        if let Some(retry) = recovery.as_ref().and_then(|r| r.retry.as_ref()) {
            settings = retry.clone();
        }
        ui.check()?;
        Ok(Some(Self {
            engine,
            dir,
            title,
            settings,
            hardware,
            addons,
            engine_hash,
            recovery,
            unsaved,
        }))
    }

    /// The rest, from the plan to the files the engine reads.
    pub fn launch(
        self,
        ctx: &Arc<Ctx>,
        ui: &dyn Ui,
        how: &How,
        mut plan: Plan,
    ) -> Done<Option<Launch>> {
        let (install, options) = (&ctx.install, &ctx.options);
        let (settings, hardware) = (self.settings, self.hardware);
        let skip_intro = settings.is("Intro", "Skip");
        if !prepare_saves(ctx, &mut plan, how, skip_intro)? {
            return Err(text!("msg.benchSave").into());
        }
        if let Some(input) = &how.input {
            plan.env.set("JAXE_INPUT_SCRIPT", input.display());
        }
        addons::set_story_quicksave(
            ctx,
            &mut plan.env,
            &settings,
            how.run.is_bench(),
            self.addons.vise_wanted,
        );
        if (options.irradiance_limit || plan.env.text("JAXE_RADEON_LIGHTING") == "1")
            && !has_radeon_lighting(&install.bin().join("shader-replace"))
        {
            ui.say(Kind::Error, vec![text!("start.noLighting")]);
            return Ok(None);
        }
        if !leaves_pads_to_sdl(&settings) && pads::dual_sense() {
            // SDL keeps out when its folder is empty, and jaxe reads the pad itself.
            plan.env
                .set("JAXE_SDL_PATH", install.bin().join("no-sdl").display());
        }
        if has(&plan.env, "JAXE_ULTRAWIDE") {
            fs::create_dir_all(install.root.join("ultrawide"))?;
        }
        neural::prepare(ctx, ui, &hardware, &settings, &mut plan, how.run)?;
        ui.check()?;
        launch::set_frame_gen_key(&mut plan);
        if options.irradiance_limit {
            irradiance::apply(&mut plan);
        }
        let has_flare = knows(&self.engine, FLARE);
        if !has_flare {
            plan.game.remove("lens_flare_intensity");
        }
        // Its settings are for one start only, and so is the game's file it gets.
        let once = how.replay || self.recovery.as_ref().is_some_and(|r| r.retry.is_some());
        let may_try = how.is_play() && !once && !is_test(ctx) && !options.irradiance_limit;
        let flicker = may_try
            .then(|| fixes::apply_flicker_plan(ctx, &hardware, &settings, &mut plan, how.run))
            .flatten();
        match once {
            true => plan.env.set("JAXE_RECOVERY_SESSION", "1"),
            false => drop(plan.env.remove("JAXE_RECOVERY_SESSION")),
        }

        fs::create_dir_all(install.logs())?;
        fs::create_dir_all(saves::data_root(ctx))?;
        let stamp = free_stamp(&install.logs());
        let program = self.dir.join(&self.title.exe);
        let mut launch = Launch {
            env: environment(ctx, &settings, &self.dir, &plan, &stamp),
            arguments: arguments(&program, &plan.cmd, skip_intro),
            program,
            log: install.logs().join(format!("run-{stamp}.log")),
            repeatable: how.is_play()
                && !once
                && !options.no_gui
                && self.engine == install.engine()
                && !is_test(ctx)
                && !has(&plan.env, "JAXE_DATA_DIR"),
            record: how.is_play(),
            engine: self.engine,
            plan,
            stamp,
            settings,
            hardware,
            engine_hash: self.engine_hash,
            recovery: self.recovery,
            unsaved: self.unsaved,
            flicker,
        };
        if !launch.write_game_settings(ctx, ui, how, &self.title, once)? {
            return Ok(None);
        }
        launch.write_notes(ctx, ui, how, has_flare, &self.addons)?;
        if how.backup.get() {
            how.backup.set(!launch.back_up(ctx, ui));
        }
        ui.check()?;
        Ok(Some(launch))
    }
}

/// What the command line changes for one start. The saved settings stay.
fn only_now(options: &Options) -> &'static [(&'static str, &'static str)] {
    if options.rx6700_test {
        &[
            ("Engine", "Auto"),
            ("Profile", "RX 6000"),
            ("ModMenu", "On"),
            ("StreamBudget", "Auto"),
        ]
    } else if options.irradiance_limit {
        &[("Engine", "Newest")]
    } else {
        &[]
    }
}

/// The settings of a Play with F10's changes, and which of them `jaxe.ini` could not take. F10's settings are read
/// again, as the window takes over its changes too, beside this start. What else the player changed since the start began
/// is for the next one: the engine and the add-ons are already chosen.
pub(super) fn after_f10(ctx: &Ctx, before: &Settings) -> (Settings, Vec<&'static str>) {
    let unsaved = sync(ctx).unwrap_or_default();
    // With what the start itself has changed, such as the folder of the cache.
    let mut settings = ctx.settings();
    for key in schema().visible().filter(|key| !sync::is_picked(key)) {
        settings.set(key, before.get(key));
    }
    settings.set("GameDir", before.get("GameDir"));
    for (key, value) in unsaved.iter().chain(only_now(&ctx.options)) {
        settings.set(key, value);
    }
    (settings, unsaved.into_iter().map(|(key, _)| key).collect())
}

/// A diagnostic start, which always runs the newest engine.
fn is_test(ctx: &Ctx) -> bool {
    let options = &ctx.options;
    options.rx6700_test || options.mesh_guard_test || options.mesh_lane_test
}

/// A newer build was put beside the engine while the game ran.
pub(super) fn finish_update(engine: &Path) -> Done {
    if !newer(engine).exists() {
        return Ok(());
    }
    match files::patiently(|| fs::rename(newer(engine), engine)) {
        Err(error) if files::is_busy(&error) => Err(text!("msg.waitGpuUpdate").into()),
        result => Ok(result?),
    }
}

/// `jaxe.exe.new`.
fn newer(engine: &Path) -> PathBuf {
    let mut name = engine.to_owned().into_os_string();
    name.push(".new");
    name.into()
}

/// The save profile may have been switched in the game or by the other launcher. Nothing starts without the one that is
/// chosen: the game would go on in another's saves.
fn check_profile(ctx: &Ctx, settings: &Settings, how: &How) -> Done {
    static DATA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|;)\s*JAXE_DATA_DIR=").expect("a valid pattern"));
    let active = saves::active_identity(ctx);
    saves::set_identity(ctx, &active, false)?;
    if how.is_play() && active != "default" && DATA.is_match(settings.get("Extra")) {
        return Err(text!("start.dataAndProfile").into());
    }
    Ok(())
}

/// The switches about saves, and the saves a start needs. `false` when the benchmark's could not be prepared.
fn prepare_saves(ctx: &Ctx, plan: &mut Plan, how: &How, skip_intro: bool) -> Done<bool> {
    let bench = how.run.is_bench();
    plan.env.remove("JAXE_SAVE_IDENTITIES");
    if how.is_play() && !has(&plan.env, "JAXE_DATA_DIR") {
        plan.env
            .set("JAXE_SAVE_IDENTITIES", saves::identity_list(ctx));
    }
    // Two parts of it stand in for a player who has none. The benchmark has a complete profile of its own.
    if skip_intro && !bench {
        let save = ctx.install.root.join("bench").join("save");
        plan.env.set("JAXE_STARTUP_PROFILE", save.display());
    } else {
        plan.env.remove("JAXE_STARTUP_PROFILE");
    }
    if bench {
        if let Some(bench) = &plan.bench {
            bench.prepare()?;
        }
        let data = PathBuf::from(plan.env.text("JAXE_DATA_DIR"));
        return match saves::initialize_benchmark(ctx, &data) {
            Err(Stop::Cancelled) => Err(Stop::Cancelled),
            result => Ok(result.is_ok()),
        };
    }
    if !has(&plan.env, "JAXE_DATA_DIR") {
        // For a player without saves. The game also starts without it.
        let _ = saves::install_bundled(ctx);
    }
    Ok(true)
}

fn leaves_pads_to_sdl(settings: &Settings) -> bool {
    static OFF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)JAXE_(DS_TRIGGERS|DUALSENSE)\s*=\s*(0|off|false|no)\b")
            .expect("a valid pattern")
    });
    OFF.is_match(settings.get("Extra"))
}

/// Two short runs can start in one second. The files of the first are never written over.
pub(super) fn free_stamp(logs: &Path) -> String {
    let now = Local::now();
    let mut stamps = (0..).map(|s| {
        let time = now + TimeDelta::seconds(s);
        time.format("%Y%m%d-%H%M%S").to_string()
    });
    let taken = |stamp: &String| {
        logs.join(format!("settings-{stamp}.txt")).is_file()
            || logs.join(format!("run-{stamp}.log.err")).is_file()
    };
    stamps.find(|stamp| !taken(stamp)).unwrap_or_default()
}
