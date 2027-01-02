//! Following the game: `Test-Ready`, `Update-GameRunning` and `Set-GameRunningLook`. The launcher steps aside while the
//! game runs and comes back when it ends, whoever started it: Play, the other launcher or a restart from F10.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::ctx::Ctx;
use crate::launch::Run;
use crate::process::{self, ENGINES};
use crate::reports::{self, Ended};
use crate::settings::Settings;
use crate::title::{self, Title};
use crate::ui::{Done, Kind, Ui};
use crate::{saves, shaders, text};

use super::other::{self, End, Foreign, Process};
use super::recovery::Recovery;
use super::sync::sync_from_game;
use super::{Started, history};

const EVERY: Duration = Duration::from_secs(2);
/// How long an engine that is ended may take to go.
const GOING: Duration = Duration::from_secs(10);

/// The game this launcher started or found running.
#[derive(Default)]
pub struct Game(Mutex<State>);

#[derive(Default)]
struct State {
    followed: Option<Followed>,
    /// What the window was last told, `$gameRunning`.
    running: bool,
    /// `$gameStart`.
    since: Option<SystemTime>,
    /// Processes the player ended to start again, `$restartPids`: that was no crash.
    restarted: Vec<u32>,
    /// Runs that Tune and the benchmark follow themselves.
    kept: Vec<(u32, Run)>,
    /// Tune or the benchmark is at work, from its first run to the end of its job. A game that turns up meanwhile is
    /// taken for theirs, such as one that started again in its own place.
    lent: bool,
    /// A launcher that is opened while the game runs stays open.
    looked: bool,
}

struct Followed {
    process: Process,
    log: Option<PathBuf>,
    recovery: Option<Recovery>,
    /// Somebody else's run in `State::kept`.
    is_kept: bool,
}

/// The fact `game`.
#[derive(Serialize)]
struct Fact {
    folder: &'static str,
    running: bool,
    /// Milliseconds since 1970.
    since: Option<u64>,
}

impl Game {
    pub fn running(&self) -> bool {
        process::engine_running()
    }

    /// Whether the game runs as the window was told, which the launcher's own checks of the graphics card are not.
    pub fn is_shown(&self) -> bool {
        self.lock().running
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the game and follows it. Nobody looks for running games in between, who would take it for another's.
    pub fn follow(&self, start: impl FnOnce() -> Done<Started>) -> Done {
        let mut state = self.lock();
        let started = SystemTime::now();
        let game = start()?;
        state.lent = false;
        state.restarted.clear();
        state.followed = Some(Followed {
            process: Process::Own {
                child: game.child,
                started,
            },
            log: Some(game.log),
            recovery: game.recovery,
            is_kept: false,
        });
        Ok(())
    }

    /// Starts a run whose caller keeps the process. That it is ended is no crash. The launcher steps aside for a
    /// benchmark, into the task bar and not out of sight as for a game; Tune does that itself, for all of its steps at
    /// once.
    pub fn lend(
        &self,
        ctx: &Arc<Ctx>,
        run: Run,
        start: impl FnOnce() -> Done<Started>,
    ) -> Done<Started> {
        let mut state = self.lock();
        let since = SystemTime::now();
        let started = start()?;
        state.kept.push((started.child.id(), run));
        state.lent = true;
        reports::next_run(ctx, since);
        Ok(started)
    }

    /// The runs of `lend` are over: a game that turns up from here on is the player's. Whether there were any. Until
    /// then the window stays aside, whatever ends: who lent it brings it back.
    pub fn returned(&self) -> bool {
        std::mem::take(&mut self.lock().lent)
    }

    /// The same for the benchmark, which has nothing else that brings the window back.
    pub fn give_back(&self, ctx: &Ctx) {
        if self.returned() && !ctx.jobs.closing() {
            ctx.window.show(true);
        }
    }
}

/// `Test-Ready` for an engine. Returns the game's folder and program.
pub fn ready_with(
    ctx: &Ctx,
    ui: &dyn Ui,
    settings: &Settings,
    engine: &Path,
) -> Done<Option<(PathBuf, Title)>> {
    if !engine.is_file() {
        let root = ctx.install.root.display();
        ui.say(Kind::Error, vec![text!("start.noEngine", &root)]);
        return Ok(None);
    }
    let game = title::current(&ctx.install, settings);
    if let Some((_, title)) = game.as_ref().filter(|(_, title)| !title.id.is_empty()) {
        saves::initialize_title(ctx, &title.id)?;
    }
    let Some((dir, title)) = game.filter(|(dir, title)| dir.join(&title.exe).is_file()) else {
        ui.say(Kind::Warning, vec![text!("start.noGame")]);
        return Ok(None);
    };
    let running = engines(ctx);
    if !running.is_empty() {
        #[cfg(windows)]
        let Some(local) = checked_game(ctx, &running) else {
            ui.say(Kind::Warning, vec![text!("start.busyElsewhere")]);
            return Ok(None);
        };
        if !ui.confirm(vec![text!("start.isRunning")]) {
            return Ok(None);
        }
        #[cfg(windows)]
        if !stop_verified(ctx, &local, true) {
            ui.say(Kind::Warning, vec![text!("start.busyElsewhere")]);
            return Ok(None);
        }
        #[cfg(not(windows))]
        {
            ctx.game.lock().restarted.clone_from(&running);
            process::end(&running);
        }
        wait_gone(ctx, &running);
        if !engines(ctx).is_empty() {
            ui.say(Kind::Warning, vec![text!("start.busyElsewhere")]);
            return Ok(None);
        }
    }
    Ok(Some((dir, title)))
}

/// The engines that run. Outside Windows, where only development happens, and in the tests, which must not end a game that
/// is played: those of this install.
pub fn engines(ctx: &Ctx) -> Vec<u32> {
    let mut found = process::running(&ENGINES);
    if cfg!(any(not(windows), test)) {
        let root = ctx.install.root.to_string_lossy().into_owned();
        found.retain(|id| other::command_line(*id).is_some_and(|line| line.contains(&root)));
    }
    found
}

/// Name matching is enough to report a busy machine. A restart or stop
/// requires one verified local game and a handle held through the decision.
#[cfg(windows)]
fn checked_game(ctx: &Ctx, ids: &[u32]) -> Option<Foreign> {
    super::scope::one(ids, |id| {
        let game = Foreign::open(id)?;
        if !game.belongs_to(&ctx.install.root) || !other::is_game(&other::command_line(id)?) {
            return None;
        }
        Some(game)
    })
}

/// The engines that run the game, whoever started them. The others compile shaders or check the graphics card.
pub fn games(ctx: &Ctx) -> Vec<u32> {
    let is_game = |id: &u32| other::command_line(*id).is_some_and(|line| other::is_game(&line));
    engines(ctx).into_iter().filter(is_game).collect()
}

/// One boundary for both the restart prompt and the assistant's explicit stop.
/// Keep the original handle while the player decides. Refuse an exit, another
/// simultaneous engine, or a change to the targeted installation.
#[cfg(windows)]
fn stop_verified(ctx: &Ctx, game: &Foreign, restart: bool) -> bool {
    super::scope::confirm_one(
        game.id,
        &engines(ctx),
        || {
            game.end().is_none()
                && game.belongs_to(&ctx.install.root)
                && other::command_line(game.id).is_some_and(|line| other::is_game(&line))
        },
        |id| {
            if restart {
                ctx.game.lock().restarted = vec![id];
            }
            process::end(&[id]);
        },
    )
    .is_some()
}

/// None means the selection is no longer an unambiguous local game.
pub(crate) fn end_games(ctx: &Ctx, ids: &[u32]) -> Option<bool> {
    #[cfg(windows)]
    {
        let local = checked_game(ctx, ids)?;
        if !stop_verified(ctx, &local, false) {
            return None;
        }
    }
    #[cfg(not(windows))]
    {
        let _ = ctx;
        process::end(ids);
    }
    Some(process::wait_gone(ids, GOING))
}

/// Waits for ended engines. The one followed counts as gone when it ended, though its handle is still open.
fn wait_gone(ctx: &Ctx, ids: &[u32]) {
    let start = Instant::now();
    while start.elapsed() < GOING {
        let ended = ctx.game.lock().followed.as_mut().and_then(|game| {
            let id = game.process.id();
            game.process.end().map(|_| id)
        });
        let left = |id: &&u32| Some(**id) != ended && !process::wait_gone(&[**id], Duration::ZERO);
        if ids.iter().find(left).is_none() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Looks every two seconds until the launcher closes.
pub fn begin(ctx: &Arc<Ctx>) {
    look(ctx);
    let ctx = ctx.clone();
    thread::spawn(move || {
        while !ctx.jobs.closing() {
            thread::sleep(EVERY);
            // One bad look must not be the last one.
            let _ = catch_unwind(AssertUnwindSafe(|| look(&ctx)));
        }
    });
}

/// `Update-GameRunning`.
pub fn look(ctx: &Arc<Ctx>) {
    let mut state = ctx.game.lock();
    let end = state.followed.as_mut().and_then(|game| game.process.end());
    // Even a run that ended before anybody looked is one.
    let ended = end.and_then(|end| state.followed.take().map(|game| (game, end)));
    // Both run as a job from their first start to their last.
    state.lent &= ctx.jobs.busy();
    if state.followed.is_none() {
        let lent = state.lent;
        state.followed = find(ctx, &mut state.kept, lent);
    }
    let on = state.followed.is_some();
    let changed = on != state.running;
    state.running = on;
    let first = !std::mem::replace(&mut state.looked, true);
    if changed && !first {
        match &state.followed {
            // A benchmark can only be given up in the window, so that stays within reach.
            Some(game) if game.is_kept => ctx.window.set_aside(),
            // Their window stays where it is until they bring it back: the next step's game has to keep the focus.
            None if state.lent => {}
            _ => ctx.window.show(!on),
        }
    }
    if changed {
        // A restart from F10 may have switched the save profile.
        let _ = saves::set_identity(ctx, &saves::active_identity(ctx), false);
    }
    let has_ended = ended.is_some();
    if let Some(run) = ended.and_then(|(game, end)| state.finish(ctx, game, end)) {
        reports::after_run(ctx, run);
    }
    if on && state.since.is_none() {
        let started = state
            .followed
            .as_ref()
            .and_then(|game| game.process.started());
        let since = started.unwrap_or_else(SystemTime::now);
        state.since = Some(since);
        reports::next_run(ctx, since);
    }
    if changed {
        ctx.window.title(&window_title(ctx, on));
    }
    show(ctx, &state);
    drop(state);
    if has_ended && !on {
        sync_from_game(ctx);
    }
    if has_ended || changed {
        ctx.touch();
    }
}

impl State {
    /// The game ended: writes the history. Returns the run when it may have crashed.
    fn finish(&mut self, ctx: &Arc<Ctx>, game: Followed, End(code): End) -> Option<Ended> {
        let process = game.process.id();
        let started = self.since.take();
        if game.is_kept {
            return None;
        }
        let restarted = self.restarted.contains(&process);
        if started.is_none() {
            // It was over before it was seen running, but it is still the next one for a check of the run before.
            let since = game.process.started().unwrap_or_else(SystemTime::now);
            reports::next_run(ctx, since);
        }
        if let Some(log) = &game.log {
            let recovery = game.recovery.filter(|_| !restarted);
            history::ended(&ctx.install, log, code, recovery);
        }
        (!restarted).then(|| Ended {
            log: game.log,
            code,
            started: started.or_else(|| game.process.started()),
            process,
        })
    }
}

/// A game that something else started. Its handle is kept: once it ended nothing could be read any more.
fn find(ctx: &Ctx, kept: &mut Vec<(u32, Run)>, lent: bool) -> Option<Followed> {
    let compiler = shaders::compiling();
    let running = engines(ctx);
    // Windows gives a number that is free again to another process.
    kept.retain(|(id, _)| running.contains(id));
    let own = |id: &u32| Some(*id) == compiler || kept.contains(&(*id, Run::Tune));
    let mut others = running.into_iter().filter(|id| !own(id));
    others.find_map(|id| {
        other::command_line(id).filter(|line| other::is_game(line))?;
        Some(Followed {
            process: Process::Other(Foreign::open(id)?),
            log: None,
            recovery: None,
            is_kept: lent || kept.iter().any(|(other, _)| *other == id),
        })
    })
}

fn window_title(ctx: &Ctx, running: bool) -> String {
    let title = format!("jaxe+ {}", ctx.install.version());
    match running {
        true => format!("{} - {}", title.trim(), text!("ui.runTitle").english()),
        false => title.trim().to_owned(),
    }
}

fn show(ctx: &Ctx, state: &State) {
    let settings = ctx.settings();
    let there = title::current(&ctx.install, &settings)
        .is_some_and(|(dir, title)| dir.join(title.exe).is_file());
    let folder = match there {
        true => "ok",
        false if settings.get("GameDir").is_empty() => "none",
        false => "missing",
    };
    let since = state
        .since
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    ctx.fact(
        "game",
        &Fact {
            folder,
            running: state.running,
            since: since.map(|time| time.as_millis() as u64),
        },
    );
}

/// The folder may have changed.
pub fn refresh(ctx: &Ctx) {
    show(ctx, &ctx.game.lock());
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::{Child, Command};

    use serde_json::Value;

    use super::*;
    use crate::cli::Options;
    use crate::ctx::Window;
    use crate::files::TempDir;
    use crate::install::Install;
    use crate::ui::{Pick, Script};

    /// Remembers what happens to the window.
    #[derive(Clone, Default)]
    struct Seen(Arc<Mutex<Vec<String>>>);

    impl Seen {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl Window for Seen {
        fn emit(&self, _: &str, _: Value) {}

        fn pick(&self, _: Pick) -> Option<PathBuf> {
            None
        }

        fn show(&self, on: bool) {
            self.0.lock().unwrap().push(format!("show {on}"));
        }

        fn set_aside(&self) {
            self.0.lock().unwrap().push("aside".to_owned());
        }

        fn title(&self, text: &str) {
            self.0.lock().unwrap().push(text.trim().to_owned());
        }
    }

    struct Place {
        ctx: Arc<Ctx>,
        seen: Seen,
        dir: TempDir,
    }

    /// An install whose engine only waits, and a game.
    fn place(name: &str) -> Place {
        let dir = TempDir::new(name).unwrap();
        let at = |path: &str| dir.path().join(path);
        let engine = at("jaxe/bin/jaxe.exe");
        // `exec` would lose the engine's name.
        #[cfg(unix)]
        crate::testing::program(&engine, "sleep 20 & wait");
        #[cfg(windows)]
        process::stand_in::put(&engine, "sleep 20000");
        fs_write(&at("jaxe/jaxe.ps1"), "");
        let game = at("game");
        fs_write(
            &at("jaxe/jaxe.ini"),
            &format!("GameDir={}\r\n", game.display()),
        );
        fs_write(&game.join("Game.exe"), "game");
        fs_write(
            &game.join("MicrosoftGame.Config"),
            r#"<Game><Executable Name="Game.exe"/><TitleId>AB12</TitleId></Game>"#,
        );
        let seen = Seen::default();
        let install = Install::new(at("jaxe"), at("local"));
        let ctx = Ctx::new(install, Options::default(), Box::new(seen.clone()));
        Place { ctx, seen, dir }
    }

    fn fs_write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    impl Place {
        fn engine(&self, args: &[&str]) -> Child {
            let program = self.dir.path().join("jaxe/bin/jaxe.exe");
            Command::new(program).args(args).spawn().unwrap()
        }

        fn started(&self, args: &[&str]) -> Started {
            Started {
                child: self.engine(args),
                log: self
                    .dir
                    .path()
                    .join("jaxe/logs/run-20260101-100000.log.err"),
                bench: None,
                recovery: None,
            }
        }

        fn end(&self) {
            process::end(&engines(&self.ctx));
        }

        fn fact(&self) -> Value {
            self.ctx.facts()["game"].clone()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            self.end();
        }
    }

    fn run(place: &Place, how: Run) -> Started {
        let start = || Ok(place.started(&["run", "Game.exe", "--execute"]));
        place.ctx.game.lend(&place.ctx, how, start).unwrap()
    }

    #[test]
    fn the_window_steps_aside_while_play_runs_and_comes_back() {
        let place = place("start-follow-play");
        look(&place.ctx);
        assert_eq!(place.seen.take(), [""; 0]);
        assert_eq!(place.fact()["folder"], "ok");
        assert_eq!(place.fact()["running"], false);

        let start = || Ok(place.started(&["run", "Game.exe", "--execute"]));
        place.ctx.game.follow(start).unwrap();
        look(&place.ctx);
        let seen = place.seen.take();
        assert_eq!(seen[0], "show false");
        assert!(
            seen[1].starts_with("jaxe+") && seen[1].contains(" - "),
            "{seen:?}"
        );
        assert!(
            place.fact()["since"]
                .as_u64()
                .is_some_and(|since| since > 1_700_000_000_000)
        );
        look(&place.ctx);
        assert_eq!(place.seen.take(), [""; 0]);

        let mut state = place.ctx.game.lock();
        let game = state.followed.as_mut().unwrap();
        process::end(&[game.process.id()]);
        let end = loop {
            if let Some(end) = game.process.end() {
                break end;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let game = state.followed.take().unwrap();
        let id = game.process.id();
        let ended = state.finish(&place.ctx, game, end).unwrap();
        assert_eq!(ended.process, id);
        assert!(ended.started.is_some());
        drop(state);
        look(&place.ctx);
        let seen = place.seen.take();
        assert_eq!(seen[0], "show true");
        assert!(!seen[1].contains(" - "), "{seen:?}");
        assert_eq!(place.fact()["running"], false);
        assert_eq!(place.fact()["since"], Value::Null);
    }

    #[test]
    fn a_game_somebody_else_started_is_followed_but_a_shader_compile_is_not() {
        let place = place("start-follow-other");
        look(&place.ctx);
        let mut compile = place.engine(&["precompile", "Game.exe"]);
        look(&place.ctx);
        assert!(!place.ctx.game.is_shown());
        let mut game = place.engine(&["run", "Game.exe", "--execute"]);
        look(&place.ctx);
        assert!(place.ctx.game.is_shown());
        assert_eq!(place.seen.take()[0], "show false");
        process::end(&[game.id()]);
        game.wait().unwrap();
        look(&place.ctx);
        assert!(!place.ctx.game.is_shown());
        assert_eq!(place.seen.take()[0], "show true");
        place.end();
        compile.wait().unwrap();
    }

    #[test]
    fn a_launcher_opened_while_the_game_runs_stays_open() {
        let place = place("start-follow-first");
        let mut game = place.engine(&["run", "Game.exe"]);
        look(&place.ctx);
        assert!(place.ctx.game.is_shown());
        assert!(!place.seen.take().contains(&"show false".to_owned()));
        place.end();
        game.wait().unwrap();
    }

    #[test]
    fn the_end_of_tune_and_the_benchmark_is_no_crash() {
        for (how, aside) in [(Run::Tune, false), (Run::Bench { custom: false }, true)] {
            let place = place("start-follow-kept");
            look(&place.ctx);
            let mut started = run(&place, how);
            look(&place.ctx);
            assert_eq!(place.ctx.game.is_shown(), aside, "{how:?}");
            place.end();
            started.child.wait().unwrap();
            let mut state = place.ctx.game.lock();
            assert_eq!(state.followed.is_some(), aside, "{how:?}");
            if let Some(game) = state.followed.take() {
                assert!(game.is_kept, "{how:?}");
                assert_eq!(state.finish(&place.ctx, game, End(Some(1))), None);
            }
            drop(state);
            look(&place.ctx);
            assert!(!place.ctx.game.is_shown(), "{how:?}");
            assert!(place.ctx.game.lock().kept.is_empty(), "{how:?}");
        }
    }

    #[test]
    fn the_window_stays_within_reach_during_a_benchmark_and_comes_back() {
        let place = place("start-follow-bench");
        look(&place.ctx);
        let mut started = run(&place, Run::Bench { custom: false });
        look(&place.ctx);
        let seen = place.seen.take();
        // Hidden, nobody could give up: Cancel is in the window only.
        assert_eq!(seen[0], "aside", "{seen:?}");
        assert!(!seen.contains(&"show false".to_owned()), "{seen:?}");
        look(&place.ctx);
        assert_eq!(place.seen.take(), [""; 0]);
        place.end();
        started.child.wait().unwrap();
        until_over(&place.ctx);
        assert_eq!(place.seen.take()[0], "show true");
    }

    #[test]
    fn a_game_that_starts_again_during_tune_or_a_benchmark_does_not_hide_the_window() {
        for how in [Run::Tune, Run::Bench { custom: false }] {
            let place = place("start-follow-again-kept");
            look(&place.ctx);
            // Tune and the benchmark are jobs for as long as they run.
            let (end, ended) = std::sync::mpsc::channel::<()>();
            crate::job::start(&place.ctx, "tune.tune", move |_, _| {
                let _ = ended.recv();
                Ok(None)
            })
            .unwrap();
            let mut first = run(&place, how);
            look(&place.ctx);
            place.seen.take();
            // It goes on in another process, as after a restart from F10.
            let mut second = place.engine(&["run", "Game.exe", "--execute"]);
            process::end(&[first.child.id()]);
            first.child.wait().unwrap();
            look(&place.ctx);
            look(&place.ctx);
            let seen = place.seen.take();
            assert!(!seen.contains(&"show false".to_owned()), "{how:?} {seen:?}");
            let mut state = place.ctx.game.lock();
            // What ends it is the launcher, so that is no crash to ask about.
            assert!(state.followed.take().is_some_and(|game| game.is_kept));
            drop(state);

            // Once the runs are over, a game is the player's again: Tune says so, the benchmark's job ends.
            if how == Run::Tune {
                place.ctx.game.returned();
            }
            look(&place.ctx);
            let state = place.ctx.game.lock();
            assert_eq!(
                state.followed.as_ref().map(|game| game.is_kept),
                Some(how != Run::Tune)
            );
            drop(state);
            place.ctx.game.lock().followed = None;
            end.send(()).unwrap();
            while place.ctx.jobs.busy() {
                thread::sleep(Duration::from_millis(5));
            }
            look(&place.ctx);
            let state = place.ctx.game.lock();
            assert!(state.followed.as_ref().is_some_and(|game| !game.is_kept));
            drop(state);
            process::end(&[second.id()]);
            second.wait().unwrap();
        }
    }

    #[test]
    fn the_window_stays_aside_when_a_game_that_started_again_ends_during_tune_or_a_benchmark() {
        for how in [Run::Tune, Run::Bench { custom: false }] {
            let place = place("start-follow-again-ends");
            look(&place.ctx);
            let (end, ended) = std::sync::mpsc::channel::<()>();
            crate::job::start(&place.ctx, "tune.tune", move |_, _| {
                let _ = ended.recv();
                Ok(None)
            })
            .unwrap();
            let mut first = run(&place, how);
            look(&place.ctx);
            // It goes on in another process, which the step or the lap then ends.
            let mut second = place.engine(&["run", "Game.exe", "--execute"]);
            process::end(&[first.child.id()]);
            first.child.wait().unwrap();
            look(&place.ctx);
            assert!(place.ctx.game.is_shown(), "{how:?}");
            process::end(&[second.id()]);
            second.wait().unwrap();
            until_over(&place.ctx);
            look(&place.ctx);
            // The next step's game must find the launcher in the task bar, not in front of it.
            let seen = place.seen.take();
            assert!(!seen.contains(&"show true".to_owned()), "{how:?} {seen:?}");
            assert!(!seen.contains(&"show false".to_owned()), "{how:?} {seen:?}");

            // It comes back when the work ends or is given up: once, and not when the launcher closes.
            place.ctx.game.give_back(&place.ctx);
            place.ctx.game.give_back(&place.ctx);
            assert_eq!(place.seen.take(), ["show true"], "{how:?}");
            end.send(()).unwrap();
            while place.ctx.jobs.busy() {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn a_launcher_that_closes_during_a_benchmark_does_not_bring_its_window_back() {
        let place = place("start-follow-bench-closing");
        look(&place.ctx);
        let mut started = run(&place, Run::Bench { custom: false });
        place.ctx.jobs.close();
        place.ctx.game.give_back(&place.ctx);
        assert_eq!(place.seen.take(), [""; 0]);
        place.end();
        started.child.wait().unwrap();
    }

    /// What the engine does instead of waiting: ends with this code after a moment.
    fn ends_with(place: &Place, code: i32) {
        let engine = place.ctx.install.engine();
        #[cfg(unix)]
        crate::testing::program(&engine, &format!("sleep 0.5; exit {code}"));
        #[cfg(windows)]
        process::stand_in::put(&engine, &format!("sleep 500\nexit {code}"));
    }

    /// Looks until the game is over, as the launcher does every two seconds.
    fn until_over(ctx: &Arc<Ctx>) {
        let since = Instant::now();
        while ctx.game.is_shown() {
            assert!(since.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(20));
            look(ctx);
        }
    }

    #[test]
    fn the_history_gets_the_code_the_game_ended_with() {
        // The last one is what a crash of the graphics driver or a bad access leaves on Windows.
        let codes: &[i32] = match cfg!(windows) {
            true => &[0, 3, -1_073_741_819],
            false => &[0, 3],
        };
        for code in codes {
            let place = place("start-follow-code");
            ends_with(&place, *code);
            look(&place.ctx);
            let start = || {
                let started = place.started(&["run", "Game.exe", "--execute"]);
                history::began(&place.ctx.install, &started.log, "started", &<_>::default());
                Ok(started)
            };
            place.ctx.game.follow(start).unwrap();
            look(&place.ctx);
            assert!(place.ctx.game.is_shown());
            until_over(&place.ctx);
            let table = place.dir.path().join("jaxe/logs/launcher/play-history.csv");
            let table = std::fs::read_to_string(table).unwrap();
            let row = format!("\"20260101-100000\",\"exited\",\"{code}\"");
            assert!(table.contains(&row), "{table}");
        }
    }

    #[test]
    fn a_restart_from_the_game_is_followed_without_the_window_coming_back() {
        let place = place("start-follow-restart");
        look(&place.ctx);
        let start = || Ok(place.started(&["run", "Game.exe", "--execute"]));
        place.ctx.game.follow(start).unwrap();
        look(&place.ctx);
        assert_eq!(place.seen.take()[0], "show false");
        // The new game runs before the old one is gone.
        let first = engines(&place.ctx);
        let mut second = place.engine(&["run", "Game.exe", "--execute"]);
        process::end(&first);
        wait_gone(&place.ctx, &first);
        look(&place.ctx);
        assert!(place.ctx.game.is_shown());
        assert!(!place.seen.take().contains(&"show true".to_owned()));
        let followed = |place: &Place| {
            let state = place.ctx.game.lock();
            state.followed.as_ref().map(|game| game.process.id())
        };
        assert_eq!(followed(&place), Some(second.id()));
        process::end(&[second.id()]);
        second.wait().unwrap();
        until_over(&place.ctx);
        assert_eq!(place.seen.take()[0], "show true");
    }

    #[test]
    fn a_launcher_closed_and_opened_during_the_game_takes_over_what_f10_changed() {
        let place = place("start-follow-closed");
        place.ctx.change(&[("CameraFov", "Default")]).unwrap();
        let data = place.dir.path().join("local/jaxe/data/AB12");
        let wrote = "fov_scale=default\r\npick_CameraFov=Default\r\n";
        fs_write(&data.join("launcher-wrote.ini"), wrote);
        fs_write(&data.join("settings.ini"), "[a]\r\nfov_scale = default\r\n");
        look(&place.ctx);
        let start = || Ok(place.started(&["run", "Game.exe", "--execute"]));
        place.ctx.game.follow(start).unwrap();
        look(&place.ctx);

        // The next launcher has only the process.
        let install = Install::new(
            place.ctx.install.root.clone(),
            place.dir.path().join("local"),
        );
        let next = Ctx::new(install, Options::default(), Box::new(Seen::default()));
        look(&next);
        assert!(next.game.is_shown());
        fs_write(&data.join("settings.ini"), "[a]\r\nfov_scale = 1.1\r\n");
        let game = engines(&next);
        process::end(&game);
        wait_gone(&place.ctx, &game);
        until_over(&next);
        assert_eq!(next.settings().get("CameraFov"), "1.1");
    }

    #[cfg(windows)]
    #[test]
    fn restart_scope_rejects_another_install_and_a_compile_job() {
        let here = place("restart-owner");
        let other = place("restart-other");
        let mut game = other.engine(&["run", "Game.exe", "--execute"]);
        let mut compile = here.engine(&["precompile"]);
        assert!(checked_game(&here.ctx, &[game.id()]).is_none());
        assert!(checked_game(&other.ctx, &[game.id()]).is_some());
        assert!(checked_game(&here.ctx, &[compile.id()]).is_none());
        assert!(checked_game(&here.ctx, &[game.id(), compile.id()]).is_none());
        assert_eq!(end_games(&here.ctx, &[game.id()]), None);
        assert_eq!(end_games(&other.ctx, &[game.id(), compile.id()]), None);
        assert_eq!(end_games(&here.ctx, &[compile.id()]), None);
        assert!(game.try_wait().unwrap().is_none());
        assert!(compile.try_wait().unwrap().is_none());
    }

    #[test]
    fn a_running_game_is_only_ended_when_the_player_agrees() {
        let place = place("start-follow-again");
        look(&place.ctx);
        let start = || Ok(place.started(&["run", "Game.exe", "--execute"]));
        place.ctx.game.follow(start).unwrap();
        look(&place.ctx);
        let (settings, engine) = (place.ctx.settings(), place.ctx.install.engine());
        let ready = |ui: &Script| ready_with(&place.ctx, ui, &settings, &engine).unwrap();

        let no = Script::answering(&[None]);
        assert!(ready(&no).is_none());
        assert_eq!(no.told().len(), 1);
        assert_eq!(engines(&place.ctx).len(), 1);

        assert!(ready(&Script::answering(&[Some(0)])).is_some());
        // What the player ended themselves is no crash.
        let mut state = place.ctx.game.lock();
        let mut game = state.followed.take().unwrap();
        assert!(state.restarted.contains(&game.process.id()));
        let end = game.process.end().unwrap();
        assert_eq!(state.finish(&place.ctx, game, end), None);
    }

    #[test]
    fn a_start_without_an_engine_or_a_game_says_which_is_missing() {
        let place = place("start-follow-missing");
        let ready = || {
            let (settings, engine) = (place.ctx.settings(), place.ctx.install.engine());
            let ui = Script::default();
            assert!(
                ready_with(&place.ctx, &ui, &settings, &engine)
                    .unwrap()
                    .is_none()
            );
            ui.told().concat()
        };
        std::fs::remove_file(place.dir.path().join("game/Game.exe")).unwrap();
        look(&place.ctx);
        assert_eq!(place.fact()["folder"], "missing");
        assert_eq!(ready(), text!("start.noGame").english());
        place.ctx.change(&[("GameDir", "")]).unwrap();
        refresh(&place.ctx);
        assert_eq!(place.fact()["folder"], "none");
        std::fs::remove_file(place.ctx.install.engine()).unwrap();
        let root = place.ctx.install.root.display().to_string();
        assert!(ready().contains(&root));
    }
}
