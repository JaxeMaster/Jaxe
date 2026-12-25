//! `Invoke-Tune`: runs the game with one step after the other until one is fast enough, and keeps the best.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::game::{Game, Launcher, close, wait};
use super::measure;
use super::steps::{Step, Steps, kept};
use crate::ctx::Ctx;
use crate::files;
use crate::settings::Settings;
use crate::store::SaveError;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Ui};

/// For a whole step, and for the part of it in the world.
const LONGEST: Duration = Duration::from_secs(7 * 60);
const IN_WORLD: Duration = Duration::from_secs(100);

/// Presses through the menus, loads the save and turns the camera.
pub const INPUT: &str =
    "45s press A\r\n60s press A\r\n75s press A\r\n90s press A\r\n20s stick r 0.6 0\r\n";

/// The fact `tune`: what the last run ended with.
#[derive(Serialize)]
struct Outcome<'a> {
    head: &'a Text,
    results: &'a [Text],
    /// What the last Tune that changed something changed, to put it back.
    changes: Vec<Change>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub key: String,
    pub from: String,
    pub to: String,
}

/// The runs of a Tune. `won` is missing when one of them had no reading.
#[derive(Debug, PartialEq)]
pub struct Runs {
    pub results: Vec<Text>,
    pub won: Option<Won>,
}

#[derive(Debug, PartialEq)]
pub struct Won {
    pub step: Step,
    pub fps: f64,
    pub reached: bool,
}

/// Runs the steps. Changes no setting.
pub fn run(ui: &dyn Ui, launcher: &dyn Launcher, mut steps: Steps, target: u32) -> Done<Runs> {
    let mut results = vec![];
    while let Some((step, settings)) = steps.next(|settings| launcher.plan(settings)) {
        ui.check()?;
        ui.step(text!("tune.testing", step.name.clone()), None);
        let Some((log, mut game)) = launcher.start(&settings)? else {
            return Ok(Runs { results, won: None });
        };
        let watched = watch(ui, game.as_mut(), &log);
        close(ui, game.as_mut());
        watched?;
        let fps = measure::fps(&log).filter(|fps| *fps > 0.0);
        // The game can take a while to close, and the player can give up meanwhile.
        ui.check()?;
        let file = log.file_name().unwrap_or_default().to_string_lossy();
        // The next step would only stand in the same menu, and a part of the comparison decides nothing.
        let Some(fps) = fps else {
            results.push(text!("tune.noReading", step.name, &file));
            return Ok(Runs { results, won: None });
        };
        let shown = measure::number(fps);
        results.push(text!("tune.reading", step.name.clone(), &shown, &file));
        if fps >= f64::from(target) {
            let reached = true;
            let won = Some(Won { step, fps, reached });
            return Ok(Runs { results, won });
        }
        steps.scored(step, fps);
    }
    let reached = false;
    let won = steps.best.map(|(step, fps)| Won { step, fps, reached });
    Ok(Runs { results, won })
}

/// Until the game ended, was in the world for long enough, or takes too long.
fn watch(ui: &dyn Ui, game: &mut dyn Game, log: &Path) -> Done {
    wait(ui, game, Duration::from_secs(3))?;
    let start = game.elapsed();
    let mut world = None;
    while !game.ended() && game.elapsed() - start < LONGEST {
        wait(ui, game, Duration::from_secs(5))?;
        if world.is_none() && measure::started(log) {
            world = Some(game.elapsed());
        }
        if world.is_some_and(|since| game.elapsed() - since >= IN_WORLD) {
            break;
        }
    }
    Ok(())
}

/// `$report`: its paragraphs for the window, and as it is in the file.
pub struct Report {
    pub lines: Vec<Text>,
    pub english: String,
}

/// Saves the settings of the step that won and writes the report.
pub fn finish(ctx: &Ctx, runs: Runs, target: u32) -> Report {
    let Runs { results, won } = runs;
    let before = ctx.store.current();
    let saved = won.map(|won| save(ctx, before, &won.step, target).map(|changes| (won, changes)));
    let (head, mut changes) = match saved {
        Some(Ok((won, changes))) => (head(won, target), changes),
        Some(Err(error)) => (unsaved(&error), vec![]),
        None => (text!("play.tuneStopped"), vec![]),
    };
    if changes.is_empty() {
        // The values of an earlier Tune are still saved, so that one can still be undone.
        changes = undoable(ctx).unwrap_or_default();
    }
    let outcome = Outcome {
        head: &head,
        results: &results,
        changes,
    };
    ctx.fact("tune", &outcome);

    let name = format!("tune-{}.txt", files::stamp());
    let shown = format!("logs\\{name}");
    let list: Vec<_> = results.iter().map(Text::english).collect();
    // In English, for those who help.
    let english = format!("{}\n\n{}\n\n{shown}", head.english(), list.join("\n"));
    let path = ctx.install.logs().join(name);
    let written = files::write_whole(&path, format!("{english}\r\n").as_bytes());
    let mut lines = vec![head];
    lines.extend(results);
    // The runs took long: their result is told even when it cannot be written down.
    lines.push(match written {
        Ok(()) => text!("tune.line", &shown),
        Err(error) => text!("app.fileError", &error),
    });
    Report { lines, english }
}

/// What the last Tune that changed something changed. `None` when there was none, or it was undone.
pub fn undoable(ctx: &Ctx) -> Option<Vec<Change>> {
    let mut last = ctx.facts().remove("tune")?;
    serde_json::from_value(last.get_mut("changes")?.take()).ok()
}

/// Only what Tune decides: whatever else changed in jaxe.ini during the long runs stays. Nothing is saved when the
/// settings `before` could not be read: an Undo would put back the defaults in their place.
fn save(
    ctx: &Ctx,
    before: Result<Settings, SaveError>,
    step: &Step,
    target: u32,
) -> Result<Vec<Change>, SaveError> {
    let before = before?;
    let keys = kept(&before, step, target);
    let list: Vec<_> = keys.iter().map(|(k, v)| (*k, v.as_str())).collect();
    ctx.change(&list)?;
    let changed = keys.into_iter().filter(|(k, v)| before.get(k) != v);
    let change = |(key, to): (&str, String)| Change {
        key: key.to_owned(),
        from: before.get(key).to_owned(),
        to,
    };
    Ok(changed.map(change).collect())
}

fn head(Won { step, fps, reached }: Won, target: u32) -> Text {
    let fps = measure::number(fps);
    if reached {
        text!("tune.kept", step.name, &fps, &target)
    } else {
        text!("tune.closest", &target, step.name, &fps)
    }
}

pub fn unsaved(error: &SaveError) -> Text {
    match error {
        SaveError::Busy => text!("app.saveBusy"),
        SaveError::Refused => text!("app.saveRefused"),
        SaveError::Missing | SaveError::Failed => text!("app.saveFailed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::Gen;
    use crate::testing;
    use crate::tune::steps::Display;
    use std::fs;

    #[test]
    fn nothing_is_saved_when_the_settings_before_could_not_be_read() {
        let test = testing::ctx("tune-unread");
        let ini = test.install.ini();
        fs::write(&ini, "Theme=Red\r\nD_lod_scale=2\r\nFrameRate=30\r\n").unwrap();
        let display = Display {
            quality: None,
            above_quality: false,
        };
        let mut steps = Steps::new(&test.settings(), Gen::Other, &display);
        let (step, _) = steps.next(|_| crate::pairs::Pairs::default()).unwrap();

        // Another program had the file for a moment and lets it go again before the save.
        let before = fs::read(&ini).unwrap();
        let busy = save(&test.ctx, Err(SaveError::Busy), &step, 60);
        assert_eq!(busy, Err(SaveError::Busy));
        assert_eq!(fs::read(&ini).unwrap(), before);

        let changes = save(&test.ctx, test.store.current(), &step, 60).unwrap();
        let from = |key| changes.iter().find(|c| c.key == key).unwrap().from.as_str();
        assert_eq!((from("D_lod_scale"), from("FrameRate")), ("2", "30"));
        assert_eq!(test.settings().get("FrameRate"), "60");
    }

    #[test]
    fn settings_that_cannot_be_read_are_not_taken_for_the_defaults() {
        let test = testing::ctx("tune-unreadable");
        assert_eq!(test.store.current(), Ok(test.settings()));
        fs::remove_file(test.install.ini()).unwrap();
        assert_eq!(test.store.current(), Err(SaveError::Missing));
        // A folder in its place cannot be read on any system.
        fs::create_dir(test.install.ini()).unwrap();
        assert!(matches!(
            test.store.current(),
            Err(SaveError::Failed | SaveError::Busy)
        ));
    }
}
