//! What Play does in the window: `$uiPlayBtn`'s click and `Start-ReviewedPlay`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use crate::ctx::Ctx;
use crate::launch::{self, Run};
use crate::settings::Settings;
use crate::ui::{Done, Kind, Stop, Ui};
use crate::{shaders, text, updates};

use super::follow;
use super::run::{How, prepare};

/// The button.
pub fn play(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done {
    if !updates::check_before_play(ctx, ui)? {
        return Ok(());
    }
    if super::classic::offer(ctx, ui, super::compat::Action::Launch)? {
        return Ok(());
    }
    offer_shaders(ctx, ui, &ctx.settings(), shaders::compile)?;
    launch(ctx, ui, &How::new(Run::Play))
}

/// *Preview Launch*, and with `replay` *Resume Previous Launch*.
pub fn reviewed(ctx: &Arc<Ctx>, ui: &dyn Ui, replay: bool) -> Done {
    if ctx.game.is_shown() {
        return Ok(());
    }
    // Nothing starts from half of an update.
    updates::recover(&ctx.install.root)?;
    if super::classic::offer(ctx, ui, super::compat::Action::Launch)? {
        return Ok(());
    }
    let how = How {
        review: true,
        replay,
        ..How::new(Run::Play)
    };
    match launch(ctx, ui, &how) {
        Err(Stop::Failed(lines)) => {
            ui.say(Kind::Warning, lines);
            Ok(())
        }
        result => result,
    }
}

fn launch(ctx: &Arc<Ctx>, ui: &dyn Ui, how: &How) -> Done {
    let started = match prepare(ctx, ui, &ctx.settings(), how) {
        Ok(Some(launch)) => ctx.game.follow(|| launch.go(ctx, ui)),
        Ok(None) => Ok(()),
        Err(stop) => Err(stop),
    };
    // Also without a start: the player may have agreed to end the game that ran.
    follow::look(ctx);
    started
}

/// Other shader settings need other shaders. Making them now avoids stutter later.
fn offer_shaders(
    ctx: &Arc<Ctx>,
    ui: &dyn Ui,
    settings: &Settings,
    compile: impl FnOnce(&Arc<Ctx>, &dyn Ui) -> Done,
) -> Done {
    let now = launch::preview(ctx).env.text("JAXE_SHADER_OPT").to_owned();
    if settings.is("ShaderOptSeen", &now) {
        return Ok(());
    }
    let had = !settings.get("ShaderOptSeen").is_empty() || has_file(&ctx.install.cache(settings));
    // Not saved, it is offered again at the next Play.
    let _ = super::save(ctx, &[("ShaderOptSeen", now)]);
    if had && ui.confirm(vec![text!("msg.shaderOffer")]) {
        let compiled = compile(ctx, ui);
        // The game prepares the rest as needed, so it starts however the compiler ended. Only a launcher that closes
        // starts nothing.
        ui.carry_on();
        if let Err(Stop::Failed(lines)) = compiled {
            ui.say(Kind::Warning, lines);
        }
    }
    ui.check()
}

/// Whether there is a file somewhere in the folder.
fn has_file(dir: &Path) -> bool {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.file_type().map(|kind| (kind, entry.path())))
        .any(|entry| {
            entry.is_ok_and(|(kind, path)| kind.is_file() || kind.is_dir() && has_file(&path))
        })
}

#[cfg(test)]
mod tests {
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::*;
    use crate::hardware::Hardware;
    use crate::job::{self, Jobs};
    use crate::testing::{self, Test};

    /// The next news of the job of this type.
    fn wait(test: &Test, kind: &str) -> Value {
        let start = Instant::now();
        loop {
            let news = test.events().into_iter().find(|(_, e)| e["type"] == kind);
            if let Some((_, news)) = news {
                return news;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no {kind}");
            sleep(Duration::from_millis(2));
        }
    }

    /// How a Play ends whose compile is stopped like this.
    fn stopped(name: &str, stop: fn(&Jobs)) -> Value {
        let test = testing::ctx(name);
        test.machine.set(Hardware::default());
        test.change(&[("ShaderOptSeen", "other")]).unwrap();
        let id = job::start(&test.ctx, "start.play", move |ctx, ui| {
            offer_shaders(ctx, ui, &ctx.settings(), |ctx, ui| {
                stop(&ctx.jobs);
                ui.check()
            })?;
            Ok(None)
        });
        let question = wait(&test, "question");
        let number = question["number"].as_u64().unwrap();
        test.jobs.answer(id.unwrap(), number, Some(0));
        wait(&test, "ended")["outcome"].clone()
    }

    #[test]
    fn a_cancelled_compile_does_not_cancel_the_play_it_was_offered_for() {
        assert_eq!(stopped("play-compile", Jobs::cancel), "done");
    }

    #[test]
    fn nothing_starts_after_a_compile_when_the_launcher_closes() {
        assert_eq!(stopped("play-closing", Jobs::close), "cancelled");
    }
}
