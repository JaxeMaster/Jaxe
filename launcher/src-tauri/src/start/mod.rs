//! Starting the game and following it: `Start-Game` and what belongs to it.

mod command;
mod engine;
mod follow;
mod game_settings;
mod history;
mod identity;
mod irradiance;
mod linked;
mod notes;
mod other;
mod pads;
#[cfg(test)]
mod parity;
mod play;
mod recipe;
mod recovery;
mod run;
mod sync;
#[cfg(test)]
mod tests;
pub mod windowless;

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply, reply};
use crate::ctx::Ctx;
use crate::launch::Run;
use crate::settings::Settings;
use crate::store::SaveError;
use crate::ui::{Done, Ui};
use crate::{job, saves, text};

pub use engine::{runs_old_engine, select_engine, use_engine, wants_package};
pub use follow::Game;
pub use run::{How, Started, start};
pub use sync::sync_from_game;

/// `Test-Ready`: the engine and the game are there, and nothing runs or the player agreed to end it.
pub fn ready(ctx: &Ctx, ui: &dyn Ui, settings: &Settings) -> Done<bool> {
    let hardware = ctx.machine.for_rules(settings);
    let engine = select_engine(&ctx.install, &hardware, settings, Run::Play);
    Ok(follow::ready_with(ctx, ui, settings, &engine)?.is_some())
}

/// Keeps settings of a start in `jaxe.ini`. Without the file there is nothing to keep them in.
fn save(ctx: &Ctx, changes: &[(String, String)]) -> Done {
    let changes: Vec<_> = changes
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    match ctx.change(&changes) {
        Ok(_) | Err(SaveError::Missing) => Ok(()),
        Err(SaveError::Busy) => Err(text!("app.saveBusy").into()),
        Err(SaveError::Refused | SaveError::Failed) => Err(text!("app.saveFailed").into()),
    }
}

pub fn begin(ctx: &Arc<Ctx>) {
    let _ = saves::set_identity(ctx, &saves::active_identity(ctx), false);
    follow::begin(ctx);
}

pub fn refresh(ctx: &Arc<Ctx>) {
    follow::refresh(ctx);
}

pub fn action(ctx: &Arc<Ctx>, name: &str, _: Value) -> Reply {
    let name = match name {
        "play" => "start.play",
        "preview" => "start.preview",
        "resume" => "start.resume",
        // The window came to the front: the player may have changed something in the game.
        "sync" => {
            sync_from_game(ctx);
            follow::look(ctx);
            return reply(());
        }
        _ => return Err(Refusal::Unknown),
    };
    let id = job::start(ctx, name, move |ctx, ui| {
        match name {
            "start.play" => play::play(ctx, ui),
            _ => play::reviewed(ctx, ui, name == "start.resume"),
        }?;
        Ok(None)
    })?;
    reply(id)
}
