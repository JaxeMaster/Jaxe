//! Starting the game and following it: `Start-Game` and what belongs to it.

pub(crate) mod classic;
mod clean_retry;
mod command;
pub(crate) mod compat;
pub(crate) mod driver;
mod engine;
pub(crate) mod exact;
#[cfg(test)]
mod f10;
mod follow;
mod game_settings;
mod gpu_retry;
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
mod plugin_retry;
mod proxy_retry;
mod radio_retry;
mod recipe;
mod recovery;
mod run;
mod runtime;
#[cfg(windows)]
mod scope;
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
use crate::text::Text;
use crate::ui::{Done, Ui};
use crate::{job, saves, text, title};

pub use engine::{runs_old_engine, select_engine, use_engine, wants_package};
pub(crate) use follow::end_games;
pub use follow::{Game, engines, games};
pub use run::{How, Started, start};
pub use sync::sync_from_game;

/// `Test-Ready`: the engine and the game are there, and nothing runs or the player agreed to end it.
pub fn ready(ctx: &Ctx, ui: &dyn Ui, settings: &Settings) -> Done<bool> {
    let hardware = ctx.machine.for_rules(settings);
    let engine = select_engine(&ctx.install, &hardware, settings, Run::Play);
    Ok(follow::ready_with(ctx, ui, settings, &engine)?.is_some())
}

/// What a start with these settings lacks. `ready` without a question or a change.
pub fn missing(ctx: &Ctx, settings: &Settings) -> Vec<Text> {
    let hardware = ctx.machine.for_rules(settings);
    let engine = select_engine(&ctx.install, &hardware, settings, Run::Play);
    let game = title::current(&ctx.install, settings)
        .is_some_and(|(dir, title)| dir.join(title.exe).is_file());
    let root = ctx.install.root.display();
    let no_engine = (!engine.is_file()).then(|| text!("start.noEngine", &root));
    no_engine
        .into_iter()
        .chain((!game).then(|| text!("start.noGame")))
        .collect()
}

/// Keeps settings of a start in `jaxe.ini`, which is made when there is none, as `Save-Settings` does.
fn save(ctx: &Ctx, changes: &[(impl AsRef<str>, impl AsRef<str>)]) -> Done {
    let changes: Vec<_> = changes
        .iter()
        .map(|(k, v)| (k.as_ref(), v.as_ref()))
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    let saved = match ctx.change(&changes) {
        Err(SaveError::Missing) => make(ctx, &changes),
        result => result.map(drop),
    };
    saved.map_err(|error| match error {
        SaveError::Busy => text!("app.saveBusy").into(),
        _ => text!("app.saveFailed").into(),
    })
}

/// A `jaxe.ini` with the settings a launcher without one has, and these.
fn make(ctx: &Ctx, changes: &[(&str, &str)]) -> Result<(), SaveError> {
    let mut settings = ctx.settings();
    if let Some((dir, _)) = title::current(&ctx.install, &settings) {
        settings.set("GameDir", &dir.to_string_lossy());
    }
    for (key, value) in changes {
        settings.set(key, value);
    }
    match ctx.store.create(&settings) {
        Ok(snapshot) => {
            ctx.show_settings(&snapshot);
            Ok(())
        }
        // Something else made one in the meantime.
        Err(SaveError::Busy) => ctx.change(changes).map(drop),
        Err(error) => Err(error),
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
