//! The game while Tune or the benchmark runs it by itself.

use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant};

use super::family;
use super::held::Job;
use crate::pairs::Pairs;
use crate::process;
use crate::settings::Settings;
use crate::ui::{Done, Ui};

/// How long the game gets to close by itself, and how long when the launcher has to close as well.
const PATIENCE: Duration = Duration::from_secs(25);
const HASTE: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(100);

/// A run of the game and its time. Tests stand in for both. The game ends when this is dropped.
pub trait Game {
    fn ended(&mut self) -> bool;
    fn ask_to_close(&mut self);
    fn kill(&mut self);
    /// Since it started.
    fn elapsed(&self) -> Duration;
    fn sleep(&mut self, time: Duration);
}

/// What Tune needs to run a step.
pub trait Launcher {
    /// `$l.Game`: what the game gets for these settings.
    fn plan(&self, settings: &Settings) -> Pairs;
    /// Starts the game and names its log. `None` when it did not start, which the player was told.
    fn start(&self, settings: &Settings) -> Done<Option<(PathBuf, Box<dyn Game>)>>;
}

/// The benchmark waits for the last log writes even if the game exited.
pub fn wait(ui: &dyn Ui, game: &mut dyn Game, time: Duration) -> Done {
    wait_for(ui, game, time, false)
}

/// `Wait-TuneStep`: a step ends as soon as its game exits.
pub fn wait_step(ui: &dyn Ui, game: &mut dyn Game, time: Duration) -> Done {
    wait_for(ui, game, time, true)
}

/// Waits in small parts, so that giving up and closing the launcher do not have to wait.
fn wait_for(ui: &dyn Ui, game: &mut dyn Game, time: Duration, stop_on_exit: bool) -> Done {
    let until = game.elapsed() + time;
    loop {
        ui.check()?;
        let left = until.saturating_sub(game.elapsed());
        if left.is_zero() || stop_on_exit && game.ended() {
            return Ok(());
        }
        game.sleep(left.min(TICK));
    }
}

/// Lets the game close by itself, and ends it when it does not.
pub fn close(ui: &dyn Ui, game: &mut dyn Game) {
    if game.ended() {
        return;
    }
    game.ask_to_close();
    let since = game.elapsed();
    while !game.ended() {
        let patience = if ui.cancelled() { HASTE } else { PATIENCE };
        if game.elapsed() - since >= patience {
            return game.kill();
        }
        game.sleep(TICK);
    }
}

/// The real one. What it started ends with it, such as a game that started again in its own place. Other installs' games
/// are not touched, unlike with `bench-watch.ps1`.
pub struct Engine {
    child: Child,
    since: Instant,
    /// Ends the game and what it starts from here on when the launcher ends without getting to it.
    job: Job,
    /// Nothing of it is left.
    over: bool,
}

impl Engine {
    /// A step of Tune.
    pub fn step(child: Child) -> Self {
        Self::new(child)
    }

    pub fn benchmark(child: Child) -> Self {
        Self::new(child)
    }

    /// What it ended with, once it has.
    pub fn code(&mut self) -> Option<i32> {
        let status = self.child.try_wait().ok().flatten();
        status.and_then(|status| status.code())
    }

    fn new(child: Child) -> Self {
        let since = Instant::now();
        let job = Job::new();
        // One that could not join is still ended below, as far as what it started can be found.
        job.add(&child);
        Self {
            child,
            since,
            job,
            over: false,
        }
    }
}

impl Game for Engine {
    fn ended(&mut self) -> bool {
        // When its state cannot be read there is nothing to wait for either.
        !matches!(self.child.try_wait(), Ok(None))
    }

    fn ask_to_close(&mut self) {
        ask_to_close(self.child.id());
    }

    fn kill(&mut self) {
        if std::mem::replace(&mut self.over, true) {
            return;
        }
        let mut started = family::of(&self.child);
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.job.end();
        // Also what it started in that moment.
        started.extend(family::of(&self.child));
        process::end(&started);
        process::wait_gone(&started, HASTE);
    }

    fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // When it ended by itself, what it started can still run.
        self.kill();
    }
}

/// `CloseMainWindow`: closes the program's first visible window that belongs to no other, as its cross would.
#[cfg(windows)]
fn ask_to_close(process: u32) {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
        WM_CLOSE,
    };
    use windows_sys::core::BOOL;

    unsafe extern "system" fn look(window: HWND, process: LPARAM) -> BOOL {
        let mut owner = 0;
        // SAFETY: `window` comes from Windows; the calls check it themselves and write only `owner`.
        unsafe {
            GetWindowThreadProcessId(window, &mut owner);
            let main = GetWindow(window, GW_OWNER).is_null() && IsWindowVisible(window) != 0;
            if owner as LPARAM != process || !main {
                return 1;
            }
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
        0
    }
    // SAFETY: `look` has the form Windows calls and uses nothing that ends before this returns.
    unsafe { EnumWindows(Some(look), process as LPARAM) };
}

#[cfg(not(windows))]
fn ask_to_close(process: u32) {
    let id = process.to_string();
    let _ = std::process::Command::new("kill").arg(id).status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Script;
    use std::process::Command;
    use std::sync::atomic::Ordering;

    /// A game that runs for a minute, and closes when it is asked to or not.
    #[cfg(unix)]
    fn game(_: &Test, reacts: bool) -> Engine {
        let script = match reacts {
            true => "exec sleep 60",
            false => "trap '' TERM; while :; do sleep 0.05; done",
        };
        let game = Engine::step(Command::new("sh").args(["-c", script]).spawn().unwrap());
        std::thread::sleep(Duration::from_millis(300));
        game
    }

    /// The same with a window, which is what is asked to close. It is beside the screen and does not take the focus.
    #[cfg(windows)]
    fn game(test: &Test, reacts: bool) -> Engine {
        use std::io::Read;
        const WINDOW: &str = r#"using System;
        using System.Windows.Forms;
        class Window : Form {
            protected override bool ShowWithoutActivation { get { return true; } }
            static void Main(string[] a) {
                var window = new Window {
                    StartPosition = FormStartPosition.Manual,
                    Location = new System.Drawing.Point(-30000, -30000)
                };
                window.FormClosing += (s, e) => e.Cancel = a[0] == "stays";
                window.Shown += (s, e) => Console.Write("!");
                var end = new Timer { Interval = 60000, Enabled = true };
                end.Tick += (s, e) => Environment.Exit(0);
                Application.Run(window);
            }
        }"#;
        let program = test.file("window.exe", testing::compiled(WINDOW));
        let mut child = Command::new(program)
            .arg(if reacts { "closes" } else { "stays" })
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut shown = [0];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut shown)
            .unwrap();
        Engine::step(child)
    }

    #[test]
    fn a_game_that_reacts_closes_by_itself() {
        let test = testing::ctx("game-reacts");
        let mut game = game(&test, true);
        assert!(!game.ended());
        close(&Script::default(), &mut game);
        assert!(game.ended() && game.elapsed() < HASTE);
    }

    #[test]
    fn a_game_that_does_not_react_is_ended_soon_when_the_launcher_closes() {
        let test = testing::ctx("game-stays");
        let mut game = game(&test, false);
        let start = game.elapsed();
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        close(&ui, &mut game);
        assert!(game.ended());
        let took = game.elapsed() - start;
        assert!(took >= HASTE && took < PATIENCE);
    }

    #[test]
    fn a_game_that_is_forgotten_ends_too() {
        let test = testing::ctx("game-forgotten");
        let game = game(&test, true);
        let id = game.child.id();
        drop(game);
        assert!(process::wait_gone(&[id], Duration::ZERO));
    }

    /// A game that goes on in another process and ends itself, as a restart from F10 does.
    #[cfg(windows)]
    #[test]
    fn a_game_that_started_again_in_its_own_place_ends_with_its_step() {
        let mut game = Engine::step(
            Command::new(process::system32("cmd.exe"))
                .args(["/c", "start", "", "/b", "ping", "-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        while !game.ended() {
            assert!(game.elapsed() < Duration::from_secs(20));
            game.sleep(TICK);
        }
        let later = family::of(&game.child);
        assert!(!later.is_empty() && !process::wait_gone(&later, Duration::ZERO));
        // Tune takes the step for over and goes on to the next.
        close(&Script::default(), &mut game);
        drop(game);
        assert!(process::wait_gone(&later, Duration::ZERO));
    }

    /// The launcher is ended in the Task Manager during a step: this test, started once more, plays it.
    #[cfg(windows)]
    #[test]
    fn the_game_of_a_step_ends_when_the_launcher_is_killed() {
        const NOTE: &str = "JAXE_TEST_KILLED_LAUNCHER";
        if let Some(note) = std::env::var_os(NOTE) {
            // It starts something after the step has it, as the engine does.
            let game = Engine::step(
                Command::new(process::system32("cmd.exe"))
                    .args(["/c", "ping -n 2 127.0.0.1 >nul & ping -n 60 127.0.0.1 >nul"])
                    .spawn()
                    .unwrap(),
            );
            std::thread::sleep(Duration::from_secs(3));
            let ids: Vec<_> = all(&game.child).iter().map(u32::to_string).collect();
            let note = std::path::PathBuf::from(note);
            std::fs::write(note.with_extension("tmp"), ids.join(" ")).unwrap();
            std::fs::rename(note.with_extension("tmp"), note).unwrap();
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let test = testing::ctx("game-launcher-killed");
        let note = test.dir().join("ids.txt");
        let name = "tune::game::tests::the_game_of_a_step_ends_when_the_launcher_is_killed";
        let mut launcher = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(NOTE, &note)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let since = Instant::now();
        while !note.is_file() {
            assert!(since.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(50));
        }
        let ids = std::fs::read_to_string(&note).unwrap();
        let ids: Vec<u32> = ids.split(' ').map(|id| id.parse().unwrap()).collect();
        assert!(ids.len() >= 2 && !process::wait_gone(&ids[1..], Duration::ZERO));
        launcher.kill().unwrap();
        launcher.wait().unwrap();
        assert!(process::wait_gone(&ids, Duration::from_secs(10)));
    }

    /// Starts another program and waits for it.
    fn parent() -> Child {
        #[cfg(unix)]
        let (shell, args) = ("sh", ["-c", "sleep 60 & wait"]);
        #[cfg(windows)]
        let (shell, args) = ("cmd.exe", ["/c", "ping -n 60 127.0.0.1 >nul"]);
        Command::new(shell).args(args).spawn().unwrap()
    }

    /// Its number and those of what it started.
    fn all(child: &Child) -> Vec<u32> {
        for _ in 0..200 {
            let started = family::of(child);
            if !started.is_empty() {
                return [vec![child.id()], started].concat();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the stand-in did not start");
    }

    #[test]
    fn a_step_and_the_benchmark_end_with_what_they_started_and_nothing_else() {
        // Another install's game.
        let mut stranger = parent();
        let strangers = all(&stranger);
        let runs: [fn(Child) -> Engine; 2] = [Engine::step, Engine::benchmark];
        for (run, forgotten) in runs.into_iter().flat_map(|run| [(run, false), (run, true)]) {
            let mut game = run(parent());
            let own = all(&game.child);
            assert!(!game.ended());
            if forgotten {
                // Given up, closed or failed.
                drop(game);
            } else {
                game.kill();
                assert!(game.ended());
            }
            assert!(process::wait_gone(&own, Duration::ZERO));
        }
        // An ended child stays in the list until somebody asks for its result.
        assert!(matches!(stranger.try_wait(), Ok(None)));
        for id in &strangers {
            assert!(!process::wait_gone(&[*id], Duration::ZERO));
        }
        process::end(&strangers);
        stranger.wait().unwrap();
    }
}
