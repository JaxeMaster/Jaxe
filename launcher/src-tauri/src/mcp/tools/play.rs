//! Starting and stopping the game for an assistant.

use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, io};

use serde_json::{Value, json};

use super::{At, Reply};
use crate::install::ROOT_VARIABLE;
use crate::{process, start};

/// How long an answer waits for the game. Shaders or downloads can take much longer.
const WAIT: Duration = Duration::from_secs(20);
const PAUSE: Duration = Duration::from_millis(200);
/// How long the server's own check of the graphics card may run on. It runs the engine too, and a start would take it
/// for a game.
const CHECK_ENDS: Duration = Duration::from_secs(5);

/// When the client's program does not let go of what its servers start.
const BOUND: &str = "Windows may end the game when the player closes this assistant. Tell them to save and quit the game \
                     first, or to start it in the launcher instead.";

/// The launcher that starts the game, while it does.
#[derive(Default)]
pub struct Play(Mutex<Option<Child>>);

enum Start {
    None,
    Goes,
    Ended(ExitStatus),
}

impl Play {
    fn lock(&self) -> MutexGuard<'_, Option<Child>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn look(&self) -> Start {
        let mut child = self.lock();
        let Some(running) = child.as_mut() else {
            return Start::None;
        };
        match running.try_wait() {
            Ok(None) => Start::Goes,
            Ok(Some(status)) => {
                *child = None;
                Start::Ended(status)
            }
            Err(_) => {
                *child = None;
                Start::None
            }
        }
    }

    /// Whether a start of this server is on its way. The launcher ends when the game runs.
    pub fn starting(&self) -> bool {
        matches!(self.look(), Start::Goes)
    }
}

pub fn start(at: &At) -> Reply {
    if at.play.starting() {
        return Err("The game is starting already. Ask `status` until it runs.".to_owned());
    }
    if let Some(check) = process::gpu_check() {
        process::wait_gone(&[check], CHECK_ENDS);
    }
    let ctx = at.ctx;
    if !start::games(ctx).is_empty() {
        return Err(
            "The game runs already. To start it anew, end it with `stop_game` first.".to_owned(),
        );
    }
    if !start::engines(ctx).is_empty() {
        return Err(
            "The engine is busy with something else, such as compiling shaders. Try again when that is done."
                .to_owned(),
        );
    }
    let missing = start::missing(ctx, &ctx.settings());
    if !missing.is_empty() {
        let reading = at.reading()?;
        let lines = missing.iter().map(|text| reading.text(&text.english()));
        return Err(lines.collect::<Vec<_>>().join("\n"));
    }

    if at.stopped() {
        return Err("The game was not started.".to_owned());
    }
    let (child, is_free) = launch(&ctx.install.root)
        .map_err(|_| "The launcher could not be started a second time to start the game.")?;
    *at.play.lock() = Some(child);
    let answer = |mut state: Value| {
        if !is_free {
            state["warning"] = BOUND.into();
        }
        Ok(state.into())
    };
    let since = Instant::now();
    let mut ended = None;
    while since.elapsed() < WAIT && !at.stopped() {
        if !start::games(ctx).is_empty() {
            return answer(json!({ "state": "running" }));
        }
        // The game was there before its launcher ended. One more look after that is enough.
        if let Some(status) = ended {
            return Err(not_started(status));
        }
        if let Start::Ended(status) = at.play.look() {
            ended = Some(status);
            continue;
        }
        thread::sleep(PAUSE);
    }
    answer(json!({
        "state": "starting",
        "note": "The start goes on. It can compile shaders, download what a mod needs, or show the player a question. \
                 Ask `status` in a while.",
    }))
}

fn not_started(status: ExitStatus) -> String {
    match status.code() {
        Some(0) => "The game does not run: the player answered a question on the screen with no, or the game ended \
                    at once. `read_log` tells more if it got that far."
            .to_owned(),
        code => format!(
            "The start failed{}. The launcher showed the reason on the player's screen; `status` and `read_log` may \
             tell more.",
            code.map(|code| format!(" with exit code {code}"))
                .unwrap_or_default()
        ),
    }
}

/// `jaxe-launcher -NoGui`, which goes on when this server ends and has none of its pipes: the client would wait for the
/// end of a server that is long gone. Whether it is free of the client's program is the other half.
fn launch(root: &Path) -> io::Result<(Child, bool)> {
    let program = env::current_exe()?;
    let command = || {
        let mut command = Command::new(&program);
        command
            .arg("-NoGui")
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // It can be relative to the folder this server is in.
        if env::var_os(ROOT_VARIABLE).is_some()
            && let Ok(root) = std::path::absolute(root)
        {
            command.env(ROOT_VARIABLE, root);
        }
        command
    };
    system::spawn(command)
}

pub fn stop(at: &At) -> Reply {
    let games = start::games(at.ctx);
    if games.is_empty() {
        return Err(if at.play.starting() {
            "The game is still starting and cannot be ended yet. Try again when `status` says that it runs."
        } else {
            "The game does not run."
        }
        .to_owned());
    }
    let stopped = start::end_games(at.ctx, &games).ok_or_else(|| {
        "Could not verify a single game from this installation. Close the game manually.".to_owned()
    })?;
    if stopped {
        Ok(json!({ "state": "stopped" }).into())
    } else {
        Err("The game was told to end and is still there. Windows may need some seconds for it: ask `status`.".to_owned())
    }
}

#[cfg(windows)]
mod system {
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};

    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP,
    };

    /// A client can keep its servers in a job that ends all of them with it. Not every job lets a program out.
    pub fn spawn(command: impl Fn() -> Command) -> io::Result<(Child, bool)> {
        let with = |flags| command().creation_flags(flags).spawn();
        let free = with(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        let free = free.map(|child| (child, true));
        free.or_else(|_| Ok((with(CREATE_NEW_PROCESS_GROUP)?, false)))
    }
}

#[cfg(not(windows))]
mod system {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    pub fn spawn(command: impl Fn() -> Command) -> io::Result<(Child, bool)> {
        Ok((command().process_group(0).spawn()?, true))
    }
}
