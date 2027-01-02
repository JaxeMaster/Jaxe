//! `Start-Compile`: prepares the known pipelines on disk, with the same settings and cache as Play.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;

use regex::Regex;

use super::cache::initialize_cache;
use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::launch::{self, Run};
use crate::process;
use crate::reports;
use crate::saves;
use crate::settings::Settings;
use crate::start;
use crate::text;
use crate::title;
use crate::transfer::plain;
use crate::ui::{Done, Kind, Stop, Ui};

/// The engine's exit code when it knows no shaders yet.
const NOTHING_YET: i32 = 3;
/// How much of a log is looked at for what went wrong.
const TAIL: u64 = 1 << 20;

static RUNNING: Mutex<Option<u32>> = Mutex::new(None);

/// Whether the shader compiler this launcher started is running, so nobody takes it for the game: `$compilePid`.
pub fn compiling() -> Option<u32> {
    *RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Start-Compile`: prepares the shaders the engine knows, with progress.
pub fn compile(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done {
    compile_with(ctx, ui, Command::spawn)
}

fn compile_with(
    ctx: &Arc<Ctx>,
    ui: &dyn Ui,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Done {
    if !super::idle() {
        return Err(text!("shaders.closeGame").into());
    }
    let settings = ctx.settings();
    let hardware = ctx.machine.for_rules(&settings);
    let engine = start::use_engine(ctx, ui, &hardware, &settings, Run::Play)?;
    if !engine.is_file() {
        return Err(text!("shaders.noEngine", &engine.display()).into());
    }
    finish_update(&engine)?;
    let engine = crate::start::driver::prepare(ctx, &settings, &engine)?;
    initialize_cache(ctx, ui)?;
    ui.step(text!("ui.compileTitle"), None);
    let command = command(ctx, &hardware, &settings, &engine);
    let logs = match Logs::new(ctx, &engine) {
        Ok(logs) => Some(logs),
        // A read-only log folder should still allow compilation in the console.
        Err(_) => {
            ui.say(Kind::Warning, vec![text!("shaders.noLog")]);
            None
        }
    };
    let code = run(ctx, ui, command, logs.as_ref(), spawn)?;
    if let (Some(logs), Some(code)) = (&logs, code) {
        logs.finish(code);
    }
    match code {
        // The launcher closes; the compiler goes on alone.
        None => Err(Stop::Cancelled),
        Some(0) => {
            ui.say(Kind::Info, vec![text!("msg.shaderReady")]);
            Ok(())
        }
        Some(NOTHING_YET) => {
            ui.say(Kind::Info, vec![text!("msg.shaderEmpty")]);
            Ok(())
        }
        Some(code) => {
            let mut lines = vec![text!("shaders.stopped", &code)];
            lines.extend(why(logs.as_ref()));
            Err(Stop::Failed(lines))
        }
    }
}

/// An update puts a new engine beside one that was in use.
fn finish_update(engine: &Path) -> Done {
    let mut new = engine.as_os_str().to_owned();
    new.push(".new");
    if !Path::new(&new).exists() {
        return Ok(());
    }
    match files::patiently(|| fs::rename(&new, engine)) {
        // The check of the graphics card runs this engine for a moment.
        Err(e) if files::is_busy(&e) => Err(text!("msg.waitGpuUpdate").into()),
        result => Ok(result?),
    }
}

/// The compiler with the game's own switches (the AMD crash fix's change the translated shaders): without them, every
/// pipeline was made again at the next game start on RX 6000 cards (Auto turns the fix on there).
fn command(ctx: &Ctx, hardware: &Hardware, settings: &Settings, engine: &Path) -> Command {
    let root = &ctx.install.root;
    let mut command = process::hidden(engine);
    command
        .arg("precompile")
        .current_dir(root)
        .stdin(Stdio::null());
    // Switches of whatever started the launcher are not the player's.
    for (name, _) in std::env::vars_os() {
        let is_switch = name.to_string_lossy().get(..5).map(str::to_uppercase);
        if is_switch.as_deref() == Some("JAXE_") {
            command.env_remove(name);
        }
    }
    let plan = launch::plan(ctx, hardware, settings, Run::Preview, None);
    command.envs(plan.env.iter());
    let game = title::current(&ctx.install, settings)
        .map_or_else(|| PathBuf::from(settings.get("GameDir")), |(dir, _)| dir);
    command
        .env("JAXE_LAUNCHER_DIR", root)
        // Read again: an old install's cache on another drive may just have become the one to use.
        .env("JAXE_CACHE_DIR", ctx.install.cache(&ctx.settings()))
        .env("JAXE_DATA_DIR", saves::data_root(ctx))
        .env("JAXE_GAME_DIR", game);
    command
}

/// Starts the compiler and follows it. `None` when the launcher closes before it is done.
fn run(
    ctx: &Ctx,
    ui: &dyn Ui,
    mut command: Command,
    logs: Option<&Logs>,
    spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
) -> Done<Option<i32>> {
    match logs {
        Some(logs) => {
            command.stdout(File::create(logs.path("log"))?);
            command.stderr(File::create(logs.path("err"))?);
        }
        None => in_console(&mut command),
    }
    #[cfg(windows)]
    const CANCELLED_HRESULT: i32 = 0x8007_04C7_u32 as i32;
    let mut child = match spawn(&mut command) {
        Ok(child) => child,
        #[cfg(windows)]
        Err(error) if matches!(error.raw_os_error(), Some(1223 | CANCELLED_HRESULT)) => {
            ui.say(Kind::Info, vec![text!("msg.compileCanceled")]);
            return Err(Stop::Cancelled);
        }
        Err(error) => return Err(text!("shaders.notStarted", &error).into()),
    };
    let _running = Running::new(child.id());
    let log = logs.map(|logs| logs.path("log"));
    let mut told = String::new();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.code().unwrap_or(-1)));
        }
        if ctx.jobs.closing() {
            return Ok(None);
        }
        if ui.cancelled() {
            // What it made so far is complete on disk: it names each file when it is whole.
            stop(&mut child);
            return Err(Stop::Cancelled);
        }
        let line = log.as_deref().and_then(progress).filter(|l| *l != told);
        if let Some(line) = line {
            ui.step(plain(line.as_bytes()), part(&line));
            told = line;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// `$compilePid`, for as long as this exists.
struct Running;

impl Running {
    fn new(id: u32) -> Self {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(windows)]
fn in_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NEW_CONSOLE, in place of the flag that hides one.
    command.creation_flags(0x0000_0010).stdin(Stdio::inherit());
}

#[cfg(not(windows))]
fn in_console(_: &mut Command) {}

/// What the compiler says about its progress in the last line of its log.
fn progress(log: &Path) -> Option<String> {
    let text = read_end(log, 8192).ok()?;
    let last = text.trim_end().rsplit('\n').next()?;
    let line = last.strip_prefix("precompile: ")?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// How far that is: its first "3 / 12".
fn part(line: &str) -> Option<f64> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| Regex::new(r"(\d+) / (\d+)").expect("a valid pattern"));
    let found = pattern.captures(line)?;
    let (done, all): (f64, f64) = (found[1].parse().ok()?, found[2].parse().ok()?);
    (all > 0.0).then(|| (done / all).min(1.0))
}

/// The end of a file, from the start of a character.
fn read_end(path: &Path, most: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(most)))?;
    let mut bytes = vec![];
    file.take(most).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The files of one attempt in `logs\compile`: `.log`, `.err`, and `.txt` for how it ended.
struct Logs {
    prefix: PathBuf,
    /// The identity of this attempt, even if the player updates before saving the logs.
    about: String,
}

impl Logs {
    fn new(ctx: &Ctx, engine: &Path) -> io::Result<Self> {
        let folder = ctx.install.logs().join("compile");
        fs::create_dir_all(&folder)?;
        let stamp = chrono::Local::now().format("precompile-%Y%m%d-%H%M%S-%3f");
        let started = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f0Z");
        let version = ctx.install.version();
        let version = if is_version(&version) {
            &version
        } else {
            "unknown"
        };
        let hash = files::sha256(engine).unwrap_or_else(|_| "unknown".to_owned());
        let logs = Self {
            prefix: folder.join(stamp.to_string()),
            about: format!(
                "started_utc={started}\r\nlauncher_version={version}\r\nengine_sha256={hash}\r\n"
            ),
        };
        // Made now: a folder that takes no file shows here, while the console can still be used.
        File::create_new(logs.path("log"))?;
        Ok(logs)
    }

    fn path(&self, extension: &str) -> PathBuf {
        let mut path = self.prefix.as_os_str().to_owned();
        path.push(".");
        path.push(extension);
        path.into()
    }

    fn finish(&self, code: i32) {
        let text = format!("exit_code={code}\r\n{}", self.about);
        // Only for bug reports; the compile itself is done.
        let _ = files::write_whole(&self.path("txt"), text.as_bytes());
    }
}

/// `^\d+(?:\.\d+){1,3}$`
fn is_version(text: &str) -> bool {
    let parts: Vec<_> = text.split('.').collect();
    let is_number = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    (2..=4).contains(&parts.len()) && parts.iter().all(is_number)
}

/// What the log says about an error, or what to do when it says nothing.
fn why(logs: Option<&Logs>) -> Vec<crate::text::Text> {
    let found = logs.and_then(|logs| {
        let path = logs.path("err");
        let tail = read_end(&path, TAIL).ok()?;
        Some(reports::diagnosis(&tail, &commit_part(&path, &tail)))
    });
    found
        .filter(|lines| !lines.is_empty())
        .unwrap_or_else(|| vec![text!("shaders.saveLogs")])
}

/// `Read-CrashRunTail`'s `$commitPrefix`: the start of a long log that ends in a failed memory allocation, up to its
/// last whole line, and never what `tail` has already.
fn commit_part(path: &Path, tail: &str) -> String {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(r"(?im)^[ \t]*memory allocation of [0-9]{1,20} bytes failed[ \t]*\r?$")
            .expect("a valid pattern")
    });
    let read = || -> io::Result<String> {
        let file = File::open(path)?;
        let before = file.metadata()?.len().saturating_sub(TAIL);
        let mut bytes = vec![];
        file.take(before.min(TAIL)).read_to_end(&mut bytes)?;
        if before > TAIL {
            let end = bytes
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1);
            bytes.truncate(end);
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    match pattern.is_match(tail) {
        true => read().unwrap_or_default(),
        false => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn progress_is_the_last_line_of_the_compiler() {
        let t = testing::ctx("compile-progress");
        let log = |text: &str| progress(&t.file("x.log", text));
        let line = "Preparing shaders 1 / 4  25% | Preparing pipelines 0 / 9  0% | 8 workers";
        assert_eq!(
            log(&format!("start\nprecompile: old\nprecompile: {line}\r\n")).unwrap(),
            line
        );
        assert_eq!(part(line), Some(0.25));
        assert_eq!(part("Loading"), None);
        assert_eq!(part("0 / 0"), None);
        assert_eq!(part("9 / 3"), Some(1.0));
        assert_eq!(log("precompile: 1 / 4\nsome warning\n"), None);
        assert_eq!(log(""), None);
        let long = format!("{}\nprecompile: 3 / 4\n", "é".repeat(9000));
        assert_eq!(log(&long).unwrap(), "3 / 4");
    }

    #[test]
    fn the_start_of_a_long_log_is_only_read_for_a_failed_allocation() {
        let t = testing::ctx("compile-commit");
        let failed = "memory allocation of 4096 bytes failed\n";
        let start = "commit 1\n".repeat(150_000);
        let log = t.file(
            "x.err",
            format!("{start}{}\n{failed}", "x".repeat(TAIL as usize)),
        );
        let tail = read_end(&log, TAIL).unwrap();
        let part = commit_part(&log, &tail);
        assert!(part.starts_with("commit 1\n") && part.ends_with("commit 1\n"));
        assert!(part.len() as u64 <= TAIL);
        assert_eq!(commit_part(&log, "nothing of the kind"), "");
        let short = t.file("y.err", failed);
        assert_eq!(commit_part(&short, failed), "");
    }

    #[cfg(windows)]
    #[test]
    fn download_marker_and_cancellation_survive_a_refused_compiler_start() {
        use crate::ui::Script;
        let t = testing::ctx("marked-compiler");
        let engine = t.file("jaxe/bin/jaxe.exe", "inert");
        testing::marker::mark(&engine);
        for code in [5, 1223, 0x8007_04c7_u32 as i32] {
            let ui = Script::default();
            let mut attempted = false;
            let result = compile_with(&t.ctx, &ui, |command| {
                attempted = true;
                assert_eq!(command.get_program(), engine);
                assert_eq!(command.get_args().next().unwrap(), "precompile");
                Err(io::Error::from_raw_os_error(code))
            });
            assert!(attempted);
            testing::marker::check(&engine);
            if code == 5 {
                let Err(Stop::Failed(lines)) = result else {
                    panic!("expected access error")
                };
                assert_eq!(lines[0].key, "shaders.notStarted");
                assert!(ui.told().is_empty());
            } else {
                assert_eq!(result, Err(Stop::Cancelled));
                assert_eq!(
                    ui.told(),
                    ["Shader compilation was canceled. The compiler did not start."]
                );
            }
        }
    }

    mod with_an_engine {
        use std::sync::atomic::Ordering;
        use std::time::Instant;

        use super::*;
        use crate::testing::Test;
        use crate::ui::Script;

        /// The variables and arguments go to a file beside the engine.
        #[cfg(unix)]
        fn engine(script: &str, _: &str) -> Vec<u8> {
            const REMEMBER: &str =
                "env | grep -E '^(JAXE_|SAMPLE)' | sort > \"$0.env\"; echo \"$*\" >> \"$0.env\"";
            format!("#!/bin/sh\n{REMEMBER}\n{script}\n").into()
        }

        #[cfg(windows)]
        fn engine(_: &str, source: &str) -> Vec<u8> {
            testing::compiled(&format!(
                r#"using System;
                using System.IO;
                using System.Linq;
                class Program {{
                    static int Main(string[] a) {{
                        var own = System.Reflection.Assembly.GetExecutingAssembly().Location;
                        var all = Environment.GetEnvironmentVariables();
                        var ours = all.Keys.Cast<string>().Where(k => k.StartsWith("JAXE_") || k.StartsWith("SAMPLE"));
                        var lines = ours.Select(k => k + "=" + all[k]).ToList();
                        lines.Add(string.Join(" ", a));
                        File.WriteAllLines(own + ".env", lines);
                        {source}
                        return 0;
                    }}
                }}"#
            ))
        }

        /// An install whose engine does this: a shell script, and C# for Windows.
        fn install(name: &str, script: &str, source: &str) -> Test {
            let t = testing::ctx(name);
            t.file("jaxe/bin/jaxe.exe", engine(script, source));
            #[cfg(unix)]
            testing::set_mode(&t.ctx.install.engine(), 0o755);
            t
        }

        fn logs(t: &Test, extension: &str) -> Vec<String> {
            let entries = fs::read_dir(t.ctx.install.logs().join("compile"));
            entries
                .into_iter()
                .flatten()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|e| e == extension))
                .map(|p| fs::read_to_string(p).unwrap())
                .collect()
        }

        #[test]
        fn it_runs_on_the_install_and_records_how_it_ended() {
            let t = install(
                "compile-done",
                "echo 'precompile: 1 / 1'; echo problem >&2",
                r#"Console.WriteLine("precompile: 1 / 1"); Console.Error.WriteLine("problem");"#,
            );
            t.file("jaxe/version.txt", "2026.12.24.1");
            t.file("jaxe/bin/jaxe.exe.new", "");
            fs::copy(
                t.ctx.install.engine(),
                t.dir().join("jaxe/bin/jaxe.exe.new"),
            )
            .unwrap();
            fs::write(
                t.ctx.install.engine(),
                engine("exit 9", "Environment.Exit(9);"),
            )
            .unwrap();
            let ui = Script::default();
            compile(&t.ctx, &ui).unwrap();
            assert_eq!(ui.told(), [text!("msg.shaderReady").english()]);
            assert!(!t.dir().join("jaxe/bin/jaxe.exe.new").exists());

            let env = fs::read_to_string(t.dir().join("jaxe/bin/jaxe.exe.env")).unwrap();
            let shared = t.ctx.install.shared();
            for line in [
                format!("JAXE_LAUNCHER_DIR={}", t.ctx.install.root.display()),
                format!("JAXE_CACHE_DIR={}", shared.join("cache").display()),
                format!("JAXE_DATA_DIR={}", shared.join("data").display()),
                "precompile".to_owned(),
            ] {
                assert!(env.lines().any(|l| l == line), "{line} in {env}");
            }
            let end = if cfg!(windows) { "\r\n" } else { "\n" };
            assert_eq!(logs(&t, "log"), [format!("precompile: 1 / 1{end}")]);
            assert_eq!(logs(&t, "err"), [format!("problem{end}")]);
            let record = &logs(&t, "txt")[0];
            let hash = files::sha256(&t.ctx.install.engine()).unwrap();
            assert!(
                record.starts_with("exit_code=0\r\nstarted_utc=20"),
                "{record}"
            );
            assert!(
                record.contains("Z\r\nlauncher_version=2026.12.24.1\r\n"),
                "{record}"
            );
            assert!(
                record.ends_with(&format!("engine_sha256={hash}\r\n")),
                "{record}"
            );
            assert_eq!(compiling(), None);
        }

        #[test]
        fn an_engine_that_knows_no_shaders_is_no_error_and_a_crash_is() {
            let t = install("compile-empty", "exit 3", "Environment.Exit(3);");
            let ui = Script::default();
            compile(&t.ctx, &ui).unwrap();
            assert_eq!(ui.told(), [text!("msg.shaderEmpty").english()]);
            let t = install(
                "compile-crash",
                "echo 'device lost' >&2; exit 101",
                r#"Console.Error.WriteLine("device lost"); Environment.Exit(101);"#,
            );
            let end = compile(&t.ctx, &Script::default());
            assert_eq!(
                end,
                Err(Stop::Failed(vec![
                    text!("shaders.stopped", &101),
                    text!("shaders.saveLogs")
                ]))
            );
        }

        #[test]
        fn a_cancelled_compile_ends_the_compiler_and_a_closing_launcher_leaves_it() {
            let t = install(
                "compile-cancel",
                "echo $$ > \"$0.id\"; exec sleep 60",
                r#"File.WriteAllText(own + ".id", "" + System.Diagnostics.Process.GetCurrentProcess().Id);
                System.Threading.Thread.Sleep(60000);"#,
            );
            let ui = Script::default();
            ui.stop.store(true, Ordering::Relaxed);
            let start = Instant::now();
            assert_eq!(compile(&t.ctx, &ui), Err(Stop::Cancelled));
            assert!(start.elapsed() < Duration::from_secs(20));
            assert_eq!(logs(&t, "txt"), Vec::<String>::new());

            t.ctx.jobs.close();
            let id = t.dir().join("jaxe/bin/jaxe.exe.id");
            let _ = fs::remove_file(&id);
            assert_eq!(compile(&t.ctx, &ui), Err(Stop::Cancelled));
            while fs::read_to_string(&id).is_ok_and(|id| id.is_empty()) || !id.exists() {
                assert!(start.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(20));
            }
            let id: u32 = fs::read_to_string(&id).unwrap().trim().parse().unwrap();
            assert!(!process::wait_gone(&[id], Duration::ZERO));
            process::end(&[id]);
        }

        #[test]
        fn without_a_log_folder_it_still_compiles() {
            let t = install("compile-no-log", "", "");
            t.file("jaxe/logs", "a file in the way");
            let ui = Script::default();
            compile_with(&t.ctx, &ui, |command| {
                // Keep the console fallback invisible during tests.
                #[cfg(windows)]
                std::os::windows::process::CommandExt::creation_flags(command, 0x0800_0000);
                command.spawn()
            })
            .unwrap();
            assert_eq!(
                ui.told(),
                [
                    text!("shaders.noLog").english(),
                    text!("msg.shaderReady").english()
                ]
            );
        }

        #[test]
        fn a_missing_engine_says_what_to_do() {
            let t = testing::ctx("compile-missing");
            let engine = t.ctx.install.engine();
            assert_eq!(
                compile(&t.ctx, &Script::default()),
                Err(text!("shaders.noEngine", &engine.display()).into())
            );
        }
    }
}
