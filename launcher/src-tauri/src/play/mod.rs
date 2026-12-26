//! The Play page: game folder, profiles, saved setups, last session. Also what the window does for itself:
//! its place on the screen (`place.rs`) and Discord.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::ini::Document;
use crate::job;
use crate::settings::Settings;
use crate::store::SaveError;
use crate::text;
use crate::text::Text;
use crate::ui::{Kind, Question};

mod discord;
mod folder;
#[cfg(test)]
mod parity;
pub mod place;
pub mod presence;
mod profiles;
pub mod session;
mod slots;
mod status;

/// What this area keeps while the launcher is open.
#[derive(Default)]
pub struct State {
    status: status::Status,
    session: session::Last,
    presence: presence::Presence,
}

pub fn begin(ctx: &Arc<Ctx>) {
    folder::adopt(ctx);
}

pub fn refresh(ctx: &Arc<Ctx>) {
    folder::tell(ctx);
    profiles::tell(ctx);
    slots::tell(ctx);
    status::tell(ctx);
    status::measure_if_due(ctx);
    session::tell(ctx);
    presence::sync(ctx);
}

#[derive(Deserialize)]
struct Slot {
    slot: u8,
}

#[derive(Deserialize)]
struct Name {
    slot: u8,
    name: String,
}

#[derive(Deserialize)]
struct Series {
    series: String,
}

#[derive(Deserialize)]
struct Look {
    /// Something may have changed the files: measure them again, however short ago that was done.
    again: bool,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "browse" => Ok(job::start(ctx, "play.browse", folder::browse)?.into()),
        "openGame" => folder::open_game(ctx),
        "openSaves" => Ok(job::start(ctx, "play.openSaves", folder::open_saves)?.into()),
        "profile" => profiles::pick(ctx, &input::<Series>(value)?.series),
        "saveSlot" => slots::save(ctx, slots::number(input::<Slot>(value)?.slot)?),
        "loadSlot" => slots::load(ctx, slots::number(input::<Slot>(value)?.slot)?),
        "renameSlot" => {
            let Name { slot, name } = input(value)?;
            slots::rename(ctx, slots::number(slot)?, &name)
        }
        "look" => {
            status::look(ctx, input::<Look>(value)?.again);
            reply(())
        }
        _ => Err(Refusal::Unknown),
    }
}

/// The settings to act on: the defaults without a file, as in `Load-Settings`, but not when it only cannot be read now.
/// Then they would name another game, or show in Discord what the player switched off.
fn settings(ctx: &Ctx) -> Result<Settings, Text> {
    match ctx.store.current() {
        Err(SaveError::Missing) => Ok(Settings::read(&Document::default())),
        Ok(settings) => Ok(settings),
        Err(_) => Err(text!("app.unreadable")),
    }
}

/// A message the window shows, with the icon the PowerShell launcher gave it.
fn told(kind: Kind, line: Text) -> Reply {
    reply(Question {
        kind,
        lines: vec![line],
        buttons: vec![text!("app.ok")],
    })
}

/// What to say when `jaxe.ini` could not be changed.
fn not_saved(error: &SaveError) -> Text {
    match error {
        SaveError::Refused => text!("app.saveRefused"),
        SaveError::Missing => text!("app.missing"),
        SaveError::Busy => text!("app.saveBusy"),
        SaveError::Failed => text!("app.saveFailed"),
    }
}
