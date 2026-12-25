//! `Repair-Pipelines`: the engine checks the driver's cache entries and sets damaged ones aside.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::ctx::Ctx;
use crate::process;
use crate::text;
use crate::ui::{Done, Kind, Ui};

/// An hour: a cache on a slow drive has many files.
const LIMIT: Duration = Duration::from_secs(3600);

/// What the engine says at the end.
#[derive(Debug, PartialEq, Eq)]
struct Checked {
    all: u64,
    isolated: u64,
    skipped: u64,
}

pub(super) fn pipelines(ctx: &Ctx, ui: &dyn Ui) -> Done {
    if !super::idle() {
        return Err(text!("msg.repairBusy").into());
    }
    let checked = check(ctx, ui)?.ok_or_else(|| text!("msg.repairError"))?;
    let Checked {
        all,
        isolated,
        skipped,
    } = checked;
    ui.say(
        Kind::Info,
        vec![text!("msg.repairDone", &all, &isolated, &skipped)],
    );
    Ok(())
}

fn check(ctx: &Ctx, ui: &dyn Ui) -> Done<Option<Checked>> {
    let engine = ctx.install.engine();
    let cache = ctx.install.cache(&ctx.settings());
    if !cache.is_absolute() || !engine.is_file() {
        return Ok(None);
    }
    ui.step(text!("tool.Repair Pipelines"), None);
    // The number of skipped entries makes the exit code an error, so only the summary counts.
    let summary = run(ui, &engine, &ctx.install.root, &cache)?;
    Ok(summary.as_deref().and_then(read_summary))
}

fn run(ui: &dyn Ui, engine: &Path, root: &Path, cache: &Path) -> Done<Option<String>> {
    let started = process::hidden(engine)
        .args(["repair-pipelines", "--apply"])
        .current_dir(root)
        .env("JAXE_CACHE_DIR", cache)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = started else {
        return Ok(None);
    };
    let mut output = child.stdout.take();
    // Read while it runs: a full pipe would stop the engine.
    let reader = thread::spawn(move || {
        let mut bytes = vec![];
        let read = output.as_mut().map(|o| o.read_to_end(&mut bytes));
        read.map(|_| String::from_utf8_lossy(&bytes).into_owned())
    });
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        let stopped = ui.check();
        if stopped.is_err() || start.elapsed() > LIMIT {
            // It renames one damaged entry after another, so it can end between any two.
            let _ = child.kill();
            let _ = child.wait();
            return stopped.map(|()| None);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(reader.join().ok().flatten())
}

fn read_summary(output: &str) -> Option<Checked> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(
            r"(?m)^Pipelines checked (\d+)  damaged (\d+)  isolated (\d+)  skipped (\d+)\r?$",
        )
        .expect("a valid pattern")
    });
    let found = pattern.captures(output)?;
    let number = |i: usize| found[i].parse().ok();
    Some(Checked {
        all: number(1)?,
        isolated: number(3)?,
        skipped: number(4)?,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::testing;
    use crate::ui::{Script, Stop};

    #[test]
    fn the_summary_counts_whatever_the_exit_code() {
        let t = testing::ctx("repair");
        testing::program(
            &t.ctx.install.engine(),
            "echo \"[$JAXE_CACHE_DIR] $*\" > \"$0.args\"\necho 'some line'\n\
             printf 'Pipelines checked 1204  damaged 3  isolated 2  skipped 1\\r\\n'\nexit 1",
        );
        let checked = check(&t, &Script::default()).unwrap();
        assert_eq!(
            checked,
            Some(Checked {
                all: 1204,
                isolated: 2,
                skipped: 1
            })
        );
        let args = std::fs::read_to_string(t.ctx.install.bin().join("jaxe.exe.args")).unwrap();
        let cache = t.ctx.install.shared().join("cache");
        assert_eq!(
            args.trim(),
            format!("[{}] repair-pipelines --apply", cache.display())
        );
    }

    #[test]
    fn an_engine_that_says_nothing_or_is_not_there_is_an_error() {
        let t = testing::ctx("repair-none");
        assert_eq!(check(&t, &Script::default()), Ok(None));
        testing::program(&t.ctx.install.engine(), "echo 'Pipelines checked many'");
        assert_eq!(check(&t, &Script::default()), Ok(None));
    }

    #[test]
    fn a_cancelled_check_ends_the_engine() {
        let t = testing::ctx("repair-cancel");
        testing::program(&t.ctx.install.engine(), "exec sleep 60");
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        let start = Instant::now();
        assert_eq!(check(&t, &ui), Err(Stop::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(20));
    }
}
