//! The engine's GPU check, `jaxe.exe gpu-probe`: it runs beside everything else and never delays Play.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::rebar::{self, Details, Probe, System};
use super::{Hardware, checking, read, show};
use crate::ctx::Ctx;
use crate::text;
use crate::text::Text;
use crate::{files, process};

/// The first start after an update (new exe, cold driver) took 10 to 20 s; warm runs take about 1 s.
const LIMIT: Duration = Duration::from_secs(30);
/// After the limit, for what the ended check still wrote.
const DRAIN: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(50);

/// The check that runs, and what the last one found.
#[derive(Default)]
pub struct Check {
    state: Mutex<State>,
    /// `$barPid`. Held while the engine starts and while it is ended.
    process: Mutex<Option<u32>>,
}

#[derive(Default)]
struct State {
    running: bool,
    last: Option<Snapshot>,
}

/// `$barSnapshot`.
#[derive(Clone)]
struct Snapshot {
    result: Result<Probe, Text>,
    system: System,
}

impl Check {
    fn with<T>(&self, act: impl FnOnce(&mut State) -> T) -> T {
        act(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// `None` until the check is done.
    pub fn details(&self, hardware: &Hardware) -> Option<Details> {
        let Snapshot { result, system } = self.with(|state| state.last.clone())?;
        let probe = result.unwrap_or_else(|failure| rebar::failed(failure, hardware));
        let today = chrono::Local::now().date_naive();
        Some(rebar::details(&probe, &system, hardware, today))
    }

    fn process(&self) -> MutexGuard<'_, Option<u32>> {
        self.process.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the engine, or nothing once the launcher closes. `end` waits for this, and then finds the process.
    fn spawn(
        &self,
        closing: impl Fn() -> bool,
        spawn: impl FnOnce() -> io::Result<Child>,
    ) -> io::Result<Option<Child>> {
        let mut process = self.process();
        if closing() {
            return Ok(None);
        }
        let child = process::start_gpu_check(spawn)?;
        *process = Some(child.id());
        Ok(Some(child))
    }

    /// The number is taken back before the process is let go, so that it is never another one's.
    fn ended(&self) {
        let mut process = self.process();
        *process = None;
        process::gpu_check_ended();
    }

    /// Ends a check that still runs. The launcher closes already, so no other starts.
    pub fn end(&self) {
        if let Some(id) = *self.process() {
            process::end(&[id]);
        }
    }
}

/// `Start-RebarProbe`. Does nothing while one runs.
pub fn start(ctx: &Arc<Ctx>) {
    let free = ctx.machine.check.with(|state| {
        let free = !state.running && !ctx.jobs.closing();
        if free {
            state.running = true;
            state.last = None;
        }
        free
    });
    if !free {
        return;
    }
    let ctx = ctx.clone();
    thread::spawn(move || {
        checking(&ctx);
        check(&ctx, LIMIT);
    });
}

fn check(ctx: &Ctx, limit: Duration) {
    let machine = &ctx.machine;
    let result = run(ctx, limit);
    // Work that is under way sees the hardware it began with.
    while ctx.jobs.busy() && !ctx.jobs.closing() {
        thread::sleep(PAUSE);
    }
    if ctx.jobs.closing() {
        return;
    }
    let changed = result.as_ref().is_ok_and(|probe| machine.correct(probe));
    let system = read::system();
    machine.check.with(|state| {
        state.running = false;
        state.last = Some(Snapshot { result, system });
    });
    show(ctx);
    if changed {
        // The profile and the launch follow from the hardware.
        ctx.touch();
    }
}

/// Runs the engine and reads its report. `Err` says why there is none.
fn run(ctx: &Ctx, limit: Duration) -> Result<Probe, Text> {
    let engine = ctx.install.engine();
    if !engine.is_file() {
        return Err(text!("hardware.engineMissing"));
    }
    let not_started = |error: std::io::Error| text!("hardware.checkNotStarted", &error);
    // Driver initialization is isolated in this process.
    let mut command = process::hidden(&engine);
    command
        .arg("gpu-probe")
        .current_dir(engine.parent().unwrap_or(Path::new(".")))
        .env("VK_LOADER_LAYERS_DISABLE", "~implicit~")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let own = &ctx.machine.check;
    let started = files::patiently(|| own.spawn(|| ctx.jobs.closing(), || command.spawn()));
    let Some(mut child) = started.map_err(not_started)? else {
        // The launcher closes, and nobody reads this.
        return Err(text!("hardware.checkIncomplete"));
    };
    let output = read_all(child.stdout.take());

    let start = Instant::now();
    let mut text = None;
    let mut timed_out = false;
    let mut code = None;
    while start.elapsed() < limit + DRAIN {
        text = text.or_else(|| output.try_recv().ok());
        code = code.or_else(|| child.try_wait().ok().flatten());
        if ctx.jobs.closing() || (text.is_some() && code.is_some()) {
            break;
        }
        if start.elapsed() >= limit && !timed_out {
            timed_out = true;
            let _ = child.kill();
        }
        thread::sleep(PAUSE);
    }
    if code.is_none() {
        let _ = child.kill();
    }
    own.ended();
    // Not waited for longer: a driver can keep an ended process for a while.
    let _ = child.try_wait();

    let mut failure = match code {
        _ if timed_out => text!("hardware.checkTimeout"),
        Some(status) if !status.success() => {
            text!("hardware.checkCode", &status.code().unwrap_or(-1))
        }
        _ => text!("hardware.checkIncomplete"),
    };
    let text = String::from_utf8_lossy(&text.unwrap_or_default()).into_owned();
    if let Some(problem) = rebar::error(&text) {
        failure = problem;
    }
    rebar::parse(&text, &failure).ok_or(failure)
}

/// Reads on a thread of its own, as a program that hangs never closes its output.
fn read_all(output: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (done, wait) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = vec![];
        if let Some(mut output) = output {
            let _ = output.read_to_end(&mut bytes);
        }
        let _ = done.send(bytes);
    });
    wait
}

#[cfg(test)]
mod tests {
    use std::ops::Deref;
    use std::sync::MutexGuard;

    use super::*;
    use crate::testing;

    /// One launcher at a time, as the number of its check is known to the whole program.
    static ONE: Mutex<()> = Mutex::new(());

    struct Test(testing::Test, #[allow(dead_code)] MutexGuard<'static, ()>);

    impl Deref for Test {
        type Target = testing::Test;

        fn deref(&self) -> &testing::Test {
            &self.0
        }
    }

    const REPORT: &str = r"JAXE_DXGI\tdiscrete\t1002:7550\t16311\tyes\tAMD Radeon RX 9070 XT\nJAXE_VK\tdiscrete\t1.4.309\tAMD 25.9.1\nJAXE_GPU\tfull\t16368\t16311\tyes\tAMD Radeon RX 9070 XT\n";

    /// A program that waits longer than any test.
    const SLEEP: &str = if cfg!(windows) { "sleep.exe" } else { "sleep" };

    /// What the stand-in for the engine does, for a shell and for the one on Windows.
    fn does<'a>(script: &'a str, steps: &'a str) -> &'a str {
        if cfg!(windows) { steps } else { script }
    }

    /// An install whose engine is a stand-in, or missing. Its hardware is known, or this PC would be asked.
    fn install(name: &str, does: &str) -> Test {
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let test = Test(testing::ctx(name), one);
        test.machine.set(Hardware {
            gpu: "AMD Radeon(TM) Graphics".into(),
            is_amd: true,
            ram_gb: 32,
            ..Hardware::default()
        });
        test.ctx.change(&[("ProfileRules", "Updated")]).unwrap();
        if !does.is_empty() {
            #[cfg(unix)]
            testing::program(&test.install.engine(), does);
            #[cfg(windows)]
            process::stand_in::put(&test.install.engine(), does);
        }
        test
    }

    fn tip(test: &Test) -> String {
        let hardware = test.machine.get();
        let details = test.machine.check.details(&hardware).expect("a result");
        details.report()
    }

    #[test]
    fn the_check_corrects_the_hardware_and_tells_the_window() {
        // It must get the word, the folder and the variable the engine expects.
        let script = format!(
            r#"[ "$1" = gpu-probe ] && [ "$VK_LOADER_LAYERS_DISABLE" = "~implicit~" ] && [ -f jaxe.exe ] && printf '{REPORT}'"#
        );
        let steps = format!(
            "env VK_LOADER_LAYERS_DISABLE=~implicit~\nhere jaxe.exe\ngpu-probe: out {REPORT}"
        );
        let test = install("probe", does(&script, &steps));
        check(&test.ctx, LIMIT);
        assert_eq!(test.machine.get().vram_gb, 16);
        assert_eq!(test.facts()["hardware"]["generation"], "RDNA4");
        assert_eq!(test.facts()["rebar"]["state"], "full");
        assert!(tip(&test).starts_with("ReBAR: Full access\r\nJaxe GPU: AMD Radeon RX 9070 XT"));
    }

    #[test]
    fn a_failed_check_says_why_and_leaves_the_hardware_alone() {
        let cases = [
            ("probe-none", "", "The main jaxe.exe is missing"),
            ("probe-exit", "exit 7", "exited with code 7"),
            (
                "probe-empty",
                does("echo hello", "out hello"),
                "report is incomplete",
            ),
            (
                "probe-error",
                does(
                    r"printf 'JAXE_GPU_ERROR\tNo adapter.\n'; exit 1",
                    "out JAXE_GPU_ERROR\\tNo adapter.\\n\nexit 1",
                ),
                "compatible GPU. No adapter.",
            ),
        ];
        for (name, script, why) in cases {
            let test = install(name, script);
            let before = test.machine.get();
            check(&test.ctx, LIMIT);
            let tip = tip(&test);
            assert!(
                tip.contains(why) && tip.contains("selection unverified"),
                "{tip}"
            );
            assert_eq!(test.machine.get(), before);
        }
    }

    #[test]
    fn a_check_that_hangs_is_ended_and_what_it_wrote_counts() {
        let dxgi = REPORT.split(r"\n").next().unwrap();
        let script = format!(r"printf '{dxgi}\n'; exec sleep 30");
        let steps = format!("out {dxgi}\\n\nsleep 30000");
        let test = install("probe-hang", does(&script, &steps));
        let start = Instant::now();
        check(&test.ctx, Duration::from_millis(400));
        assert!(start.elapsed() < Duration::from_secs(5));
        let tip = tip(&test);
        assert!(
            tip.contains("Likely active") && tip.contains("timed out"),
            "{tip}"
        );
        assert_eq!(process::gpu_check(), None);
    }

    #[test]
    fn closing_the_launcher_ends_the_check() {
        let test = install("probe-close", does("exec sleep 30", "sleep 30000"));
        start(&test.ctx);
        start(&test.ctx);
        let process = |test: &Test| *test.machine.check.process();
        let begun = Instant::now();
        while process(&test).is_none() {
            assert!(begun.elapsed() < Duration::from_secs(5));
            thread::sleep(PAUSE);
        }
        let id = process(&test).unwrap();
        assert!(!process::running(&[SLEEP, "jaxe.exe"]).contains(&id));
        test.ctx.jobs.close();
        test.machine.close();
        assert!(process::wait_gone(&[id], Duration::from_secs(5)));
    }

    #[test]
    fn a_check_that_just_starts_is_not_the_game_and_ends_with_the_launcher() {
        let test = install("probe-gap", "");
        let (tell, started) = mpsc::channel();
        #[cfg(windows)]
        process::stand_in::put(&test.dir().join(SLEEP), "sleep 30000");
        let program = match cfg!(windows) {
            true => test.dir().join(SLEEP),
            false => SLEEP.into(),
        };
        let slow = || {
            let child = std::process::Command::new(&program).arg("30").spawn()?;
            tell.send(child.id()).unwrap();
            // The process is there, and nobody was told its number yet.
            thread::sleep(Duration::from_millis(300));
            Ok(child)
        };
        thread::scope(|scope| {
            let check = &test.machine.check;
            let jobs = &test.ctx.jobs;
            let child = scope.spawn(move || check.spawn(|| jobs.closing(), slow));
            let id = started.recv().unwrap();
            assert!(!process::running(&[SLEEP]).contains(&id));
            jobs.close();
            test.machine.close();
            let mut child = child.join().unwrap().unwrap().expect("it was started");
            let code = child.wait().unwrap();
            assert!(!code.success(), "ended, not run to its end");
            check.ended();
        });
    }

    #[test]
    fn nothing_starts_once_the_launcher_closes() {
        let test = install("probe-closed", does("exec sleep 30", "sleep 30000"));
        let jobs = &test.ctx.jobs;
        jobs.close();
        test.machine.close();
        let own = &test.machine.check;
        let started = own.spawn(|| jobs.closing(), || panic!("nobody would end it"));
        assert!(started.unwrap().is_none());
        check(&test.ctx, LIMIT);
        assert_eq!(process::gpu_check(), None);
    }
}
