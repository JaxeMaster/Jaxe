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
    offer_shaders(ctx, ui, &ctx.settings())?;
    launch(ctx, ui, &How::new(Run::Play))
}

/// *Preview Launch*, and with `replay` *Resume Previous Launch*.
pub fn reviewed(ctx: &Arc<Ctx>, ui: &dyn Ui, replay: bool) -> Done {
    if ctx.game.is_shown() {
        return Ok(());
    }
    // Nothing starts from half of an update.
    updates::recover(&ctx.install.root)?;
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
fn offer_shaders(ctx: &Arc<Ctx>, ui: &dyn Ui, settings: &Settings) -> Done {
    let now = launch::preview(ctx).env.text("JAXE_SHADER_OPT").to_owned();
    if settings.is("ShaderOptSeen", &now) {
        return Ok(());
    }
    let had = !settings.get("ShaderOptSeen").is_empty() || has_file(&ctx.install.cache(settings));
    super::save(ctx, &[("ShaderOptSeen".to_owned(), now)])?;
    if had && ui.confirm(vec![text!("msg.shaderOffer")]) {
        match shaders::compile(ctx, ui) {
            // The game prepares them as needed.
            Err(Stop::Failed(lines)) => ui.say(Kind::Warning, lines),
            result => result?,
        }
    }
    Ok(())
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
