//! The player's own themes: one JSON file each, which everybody can write, change and give away. What they can hold is
//! in `schema/theme.json`; `values.rs` and `css.rs` keep a stranger's theme from loading or running anything.

mod catalog;
mod content;
mod css;
mod current;
mod files;
mod folder;
mod json;
mod names;
mod recycle;
#[cfg(test)]
mod tests;
mod values;

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;

pub use current::{Overlay, State, open, overlay, refresh};

pub fn begin(ctx: &Arc<Ctx>) {
    current::watch(ctx);
}

/// `-DefaultTheme`: turns the player's own theme off in the install this program is in. The file stays.
pub fn default_theme() {
    if let Some(install) = crate::install::Install::find() {
        current::turn_off_in(&folder::Folder::of(&install));
    }
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
struct Use {
    id: Option<String>,
}

#[derive(Deserialize)]
struct Pick {
    look: folder::Look,
}

#[derive(Deserialize)]
struct Trial {
    number: u64,
}

#[derive(Deserialize)]
struct Rename {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Css {
    css: String,
}

#[derive(Deserialize)]
struct Save {
    /// None for a theme that has no file yet.
    id: Option<String>,
    /// The content the editor began with, and what it is now.
    was: Map<String, Value>,
    now: Map<String, Value>,
    /// Also what somebody else changed meanwhile. The player was asked.
    over: bool,
}

/// The window names a theme by its id, which is only ever compared with the files that are there. Paths come from the
/// system's dialogs.
pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "use" => {
            let on_trial = match input::<Use>(value)?.id {
                Some(id) => current::turn_on(ctx, &id)?,
                None => {
                    current::turn_off(ctx);
                    false
                }
            };
            reply(on_trial)
        }
        "look" => {
            current::set_look(ctx, input::<Pick>(value)?.look)?;
            reply(())
        }
        "keep" => {
            current::keep(ctx, input::<Trial>(value)?.number)?;
            reply(())
        }
        "back" => {
            current::back(ctx, input::<Trial>(value)?.number);
            reply(())
        }
        "reset" => {
            current::turn_off(ctx);
            reply(())
        }
        "read" => {
            let read = files::read(ctx, &input::<Id>(value)?.id)?;
            reply(json!({
                "theme": read.theme.all,
                "notes": read.theme.notes,
                "comments": read.json.comments,
            }))
        }
        "save" => {
            let Save { id, was, now, over } = input(value)?;
            let saved = files::save(ctx, id.as_deref(), &was, now, over)?;
            // The player looks at it, so it stays on.
            if let Some(id) = &saved.id {
                current::turn_on(ctx, id)?;
            }
            reply(saved)
        }
        // While the player types: what a save would refuse.
        "check" => reply(css::problem(&input::<Css>(value)?.css)),
        "duplicate" => {
            let id = files::duplicate(ctx, &input::<Id>(value)?.id)?;
            current::turn_on(ctx, &id)?;
            reply(id)
        }
        "rename" => {
            let Rename { id, name } = input(value)?;
            let name = content::tidy_name(&name).ok_or(Refusal::Unknown)?;
            files::rename(ctx, &id, &name)?;
            refresh(ctx);
            reply(())
        }
        "image" => reply(files::image(ctx)?),
        "folder" => {
            files::open_folder(ctx)?;
            reply(())
        }
        "import" => Ok(job::start(ctx, "themes.import", files::import)?.into()),
        "export" => {
            let id = input::<Id>(value)?.id;
            Ok(job::start(ctx, "themes.export", move |ctx, ui| {
                files::export(ctx, ui, &id)
            })?
            .into())
        }
        "delete" => {
            let id = input::<Id>(value)?.id;
            Ok(job::start(ctx, "themes.delete", move |ctx, ui| {
                files::delete(ctx, ui, &id)
            })?
            .into())
        }
        _ => Err(Refusal::Unknown),
    }
}
