//! The engine's process: what it gets, the files that are written before it and what is kept once it runs.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::launch::{self, Plan, Run};
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::title::Title;
use crate::ui::{Done, Kind, Question, Stop, Ui};
use crate::{addons, files, fixes, process, saves, transfer};

use super::game_settings::{self, Files, Rules};
use super::recovery::Recovery;
use super::run::{How, Started};
use super::{history, notes, recipe};

/// A start that only needs its process.
pub struct Launch {
    pub(super) engine: PathBuf,
    /// As they are typed in a console.
    pub(super) arguments: Vec<String>,
    pub(super) program: PathBuf,
    /// Every `JAXE_*` variable the engine gets.
    pub(super) env: Pairs,
    pub(super) plan: Plan,
    /// `run-<stamp>.log`.
    pub(super) log: PathBuf,
    pub(super) stamp: String,
    pub(super) settings: Settings,
    pub(super) hardware: Hardware,
    pub(super) engine_hash: String,
    pub(super) recovery: Option<Recovery>,
    /// The settings F10 changed that `jaxe.ini` could not take.
    pub(super) unsaved: Vec<&'static str>,
    /// The line of the flicker test for the log.
    pub(super) flicker: Option<String>,
    /// Belongs into the history.
    pub(super) record: bool,
    /// Can be started again with *Resume Previous Launch*.
    pub(super) repeatable: bool,
}

impl Launch {
    /// The game's own settings file, after the player has seen what starts. `false` when they do not want it.
    pub(super) fn write_game_settings(
        &mut self,
        ctx: &Ctx,
        ui: &dyn Ui,
        how: &How,
        title: &Title,
        once: bool,
    ) -> Done<bool> {
        let own_data = PathBuf::from(self.plan.env.text("JAXE_DATA_DIR"));
        let data = saves::data_root(ctx);
        let bench = how.run.is_bench();
        // Without an id the game has no folder there, and its files would end up in that of all games.
        let files = (!title.id.is_empty())
            .then(|| Files::new(if bench { &own_data } else { &data }, &title.id));
        let rules = Rules {
            hardware: &self.hardware,
            tune: how.is_tune(),
            old_engine: self.engine == ctx.install.rx6000_engine(),
            window: !ctx.options.no_gui,
            unsaved: &self.unsaved,
        };
        if how.review || how.replay {
            let mut shown = self.plan.clone();
            shown.env = self.env.clone();
            shown.game = match &files {
                None => shown.game,
                Some(_) if once => game_settings::plain_values(&shown.game),
                Some(files) => files.preview(&shown.game, &self.settings, &rules)?,
            };
            if !confirm(ctx, ui, &self.hardware, &self.settings, &shown, self) {
                return Ok(false);
            }
        }
        let Some(files) = files else {
            return Ok(true);
        };
        if once {
            files.write_recovery(&self.plan.game)?;
        } else {
            let (game, settings) = (&mut self.plan.game, &mut self.settings);
            files.write(ctx, game, settings, &rules, !bench)?;
        }
        if !bench && !own_data.as_os_str().is_empty() {
            // Into a data folder of the player's own only when the game was there before.
            let to = Files::new(&own_data, &title.id).settings();
            if to.parent().is_some_and(Path::is_dir)
                && let Ok(now) = fs::read(Files::new(&data, &title.id).settings())
            {
                let _ = files::write_whole(&to, &now);
            }
        }
        Ok(true)
    }

    /// What this start uses, for the player and for people who help.
    pub(super) fn write_notes(
        &self,
        ctx: &Ctx,
        ui: &dyn Ui,
        how: &How,
        has_flare: bool,
        prepared: &addons::Prepared,
    ) -> Done {
        let logs = ctx.install.logs();
        let run = notes::Run {
            settings: &self.settings,
            hardware: &self.hardware,
            engine: &self.engine,
            engine_hash: &self.engine_hash,
            plan: &self.plan,
            env: &self.env,
            has_flare,
            flicker: self.flicker.as_deref(),
            input: how.input.as_deref(),
            mode: match how.run {
                Run::Tune => "tune",
                Run::Bench { .. } => "benchmark",
                _ if has(&self.plan.env, "JAXE_INPUT_SCRIPT") => "script",
                _ => "play",
            },
            vise: prepared,
        };
        notes::write(
            ctx,
            &run,
            &logs.join(format!("settings-{}.txt", self.stamp)),
        )?;
        if !ctx.options.no_gui {
            // Apart from the newest logs, which are sent with a report.
            let copy = format!("launcher/launcher-{}.jaxe.ini", self.stamp);
            let copied = fs::create_dir_all(logs.join("launcher"))
                .and_then(|()| transfer::write_settings(&self.settings, &logs.join(copy)));
            warn(ui, copied.map_err(Stop::from), |why| {
                text!("start.noCopy", &why)
            });
        }
        Ok(())
    }

    /// `Backup-LaunchSave`, for the player's own saves. Whether nothing is left to copy.
    pub(super) fn back_up(&self, ctx: &Ctx, ui: &dyn Ui) -> bool {
        if has(&self.plan.env, "JAXE_DATA_DIR") {
            return true;
        }
        let result = saves::backup_before_start(ctx);
        let done = result.is_ok();
        warn(ui, result.flatten(), |why| text!("start.noBackup", &why));
        done
    }

    pub(super) fn command(&self, ctx: &Ctx) -> io::Result<Command> {
        let mut command = process::hidden(&self.engine);
        // Switches of whatever started the launcher, and of an earlier start, are not this one's.
        for (name, _) in std::env::vars_os() {
            if is_switch(&name.to_string_lossy()) {
                command.env_remove(name);
            }
        }
        if ctx.options.irradiance_limit {
            command.env("RUST_LOG", "info");
        }
        command
            .envs(self.env.iter())
            .arg("run")
            .arg(&self.program)
            // The rest has the program as one word in quotes.
            .args(&self.arguments[2..])
            .current_dir(&ctx.install.root)
            .stdin(Stdio::null())
            .stdout(File::create(&self.log)?)
            .stderr(File::create(self.errors())?);
        Ok(command)
    }

    /// `run-<stamp>.log.err`, with most of what the engine says.
    fn errors(&self) -> PathBuf {
        let mut name = self.log.clone().into_os_string();
        name.push(".err");
        name.into()
    }

    /// Starts the engine. Once it runs, nothing here may fail: the caller has to know about it.
    pub fn go(self, ctx: &Ctx, ui: &dyn Ui) -> Done<Started> {
        let (install, log) = (&ctx.install, self.errors());
        let history = |state| {
            if self.record {
                history::began(install, &log, state, &self.plan);
            }
        };
        let child = match self.command(ctx).and_then(|mut command| command.spawn()) {
            Ok(child) => child,
            Err(error) => {
                history("failed");
                return Err(text!("start.failed", &error).into());
            }
        };
        if let Some(line) = self.flicker.as_deref().filter(|l| l.ends_with(" trial")) {
            fixes::flicker_started(ctx, line);
        }
        history("started");
        if self.repeatable {
            let _ = recipe::save(ctx, &self.settings, &self.hardware, &self.engine_hash);
        }
        if self.plan.first_dred && has(&self.env, "JAXE_D3D12_DRED") {
            let mark = install.logs().join("dred-once");
            let marked = files::write_whole(&mark, self.stamp.as_bytes());
            warn(ui, marked.map_err(Stop::from), |why| {
                text!("start.noDredMark", &why)
            });
        }
        if self.plan.capture_once {
            warn(ui, super::save(ctx, &[("CrashData", "Off")]), |why| {
                text!("start.captureStays", &why)
            });
        }
        let bench = self.plan.env.get("JAXE_DRIVE_DIR").map(PathBuf::from);
        Ok(Started {
            child,
            log,
            bench,
            recovery: self.recovery,
        })
    }
}

/// Every `JAXE_*` variable of the engine. An empty one is not set, as in Windows.
pub(super) fn environment(
    ctx: &Ctx,
    settings: &Settings,
    game: &Path,
    plan: &Plan,
    stamp: &str,
) -> Pairs {
    let install = &ctx.install;
    let (bin, logs) = (install.bin(), install.logs());
    let mut env: Pairs = [
        ("JAXE_GAME_DIR", game.to_owned()),
        ("JAXE_LAUNCHER_DIR", install.root.clone()),
        ("JAXE_CACHE_DIR", install.cache(settings)),
        ("JAXE_DATA_DIR", saves::data_root(ctx)),
        ("JAXE_FSR_PATH", bin.join("fsr")),
        ("JAXE_DLSS_PATH", bin.join("dlss")),
        ("JAXE_XESS_PATH", bin.join("xess")),
    ]
    .iter()
    .map(|(name, path)| (*name, path.to_string_lossy()))
    .collect();
    for (name, value) in plan.env.iter() {
        env.set(name, value);
    }
    if settings.on("DebugMode") || settings.on("CrashData") || plan.capture_once {
        for (name, file) in [
            ("JAXE_CULL_TRACE", "cull"),
            ("JAXE_UPLOAD_JOURNAL", "journal"),
        ] {
            if !has(&env, name) {
                env.set(name, logs.join(format!("{file}-{stamp}.bin")).display());
            }
        }
    }
    let set: Vec<_> = env.iter().filter(|(_, value)| !value.is_empty()).collect();
    set.into_iter().collect()
}

pub fn arguments(program: &Path, cmd: &[String], skip_intro: bool) -> Vec<String> {
    let mut all = vec![
        "run".to_owned(),
        format!("\"{}\"", program.display()),
        "--execute".to_owned(),
    ];
    all.extend(cmd.iter().cloned());
    all.push("--".to_owned());
    if skip_intro {
        all.push("-skipToIIS".to_owned());
    }
    all
}

/// Something beside the start did not work. The game starts all the same.
fn warn(ui: &dyn Ui, result: Done, say: fn(String) -> Text) {
    if let Err(Stop::Failed(lines)) = result {
        let why: Vec<_> = lines.iter().map(Text::english).collect();
        ui.toast("E7BA", say(why.join(" ")));
    }
}

pub(super) fn has(env: &Pairs, name: &str) -> bool {
    !env.text(name).is_empty()
}

fn is_switch(name: &str) -> bool {
    name.get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case("JAXE_"))
}

/// `Confirm-LaunchPreview`.
fn confirm(
    ctx: &Ctx,
    ui: &dyn Ui,
    hardware: &Hardware,
    settings: &Settings,
    shown: &Plan,
    launch: &Launch,
) -> bool {
    let (engine, arguments) = (&launch.engine, &launch.arguments);
    let lines = launch::preview_lines(ctx, hardware, settings, shown, engine, arguments);
    ui.ask(Question {
        kind: Kind::Listing,
        lines: vec![
            text!("tool.Preview Launch"),
            text!("start.lines", &lines.join("\n")),
        ],
        buttons: vec![text!("preview.play"), text!("tk.cancel")],
    }) == Some(0)
}
