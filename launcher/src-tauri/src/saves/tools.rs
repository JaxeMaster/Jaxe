//! The tools of the Saves group, as the window asks for them.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::sources::{self, Homes};
use super::{closed, import, place, profiles, title_id};
use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::files::patiently;
use crate::job;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Picked, Ui};

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    let number = match name {
        "profiles" => return reply(known_profiles(ctx)?),
        "sources" => {
            let Backups { restore } = input(value)?;
            return reply(list(ctx, restore)?);
        }
        "profile" => {
            let change: Change = input(value)?;
            job::start(ctx, "saves.profile", move |ctx, ui| {
                let name = change_profile(ctx, ui, &change)?;
                Ok(Some(text!("saves.nowActive", &name)))
            })?
        }
        "import" => {
            let choice: Choice = input(value)?;
            job::start(ctx, "saves.import", move |ctx, ui| {
                from_list(ctx, ui, &choice)?;
                Ok(None)
            })?
        }
        "browse" => job::start(ctx, "saves.browse", |ctx, ui| {
            let what = (Picked::Folder, text!("save.folder"), None);
            picked(ctx, ui, what, None, |path| {
                Some(text!("save.importConfirm", &path.display()))
            })
        })?,
        "folder" => job::start(ctx, "saves.folder", |ctx, ui| {
            let what = (Picked::Folder, text!("saves.pickFolder"), None);
            picked(ctx, ui, what, None, |_| None)
        })?,
        "file" => job::start(ctx, "saves.file", |ctx, ui| {
            has_game(ctx)?;
            let filter: Filter = ("Save zip or another install (jaxe.exe)", &["zip", "exe"]);
            let what = (Picked::Open, text!("saves.pickFile"), Some(filter));
            picked(ctx, ui, what, None, |_| None)
        })?,
        "preset" => job::start(ctx, "saves.preset", |ctx, ui| {
            has_game(ctx)?;
            let what = (
                Picked::Open,
                text!("saves.pickPreset"),
                Some(("Save preset", &["zip"][..])),
            );
            let start = ctx.install.root.join("saves").join("presets");
            picked(ctx, ui, what, Some(start), |path| {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                Some(text!("saves.presetConfirm", &name))
            })
        })?,
        "resetGame" => job::start(ctx, "saves.resetGame", |ctx, ui| {
            reset_game(ctx, ui)?;
            Ok(None)
        })?,
        _ => return Err(Refusal::Unknown),
    };
    Ok(number.into())
}

#[derive(Serialize)]
struct Known {
    /// Empty when none of them is the active one.
    active: String,
    profiles: Vec<Named>,
    /// Why nothing can be played or saved until another one is chosen.
    problem: Option<Text>,
}

#[derive(Serialize)]
struct Named {
    id: String,
    name: String,
}

/// What `Show-IdentityPicker` shows. It also opens when the active profile is gone, to choose another.
fn known_profiles(ctx: &Ctx) -> Done<Known> {
    closed(text!("msg.repairBusy"))?;
    let active = profiles::active_id(&ctx.install);
    let profiles = profiles::all(&ctx.install)?;
    let known = profiles.iter().any(|profile| profile.id == active);
    let named = |profile: profiles::Profile| Named {
        id: profile.id,
        name: profile.name,
    };
    Ok(Known {
        active: if known { active } else { String::new() },
        profiles: profiles.into_iter().map(named).collect(),
        problem: (!known).then(|| text!("saves.unavailable")),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum What {
    New,
    Copy,
    Rename,
    Select,
}

#[derive(Deserialize)]
struct Change {
    what: What,
    /// The profile that is picked in the list.
    id: String,
    name: String,
}

/// The buttons of `Show-IdentityPicker`. Each also makes the profile the active one, whose name this returns.
fn change_profile(ctx: &Ctx, ui: &dyn Ui, change: &Change) -> Done<String> {
    let install = &ctx.install;
    let new;
    let id = match change.what {
        What::New => {
            new = profiles::create(install, &change.name, None, ui)?;
            &new
        }
        What::Copy if title_id(ctx).is_none() => return Err(text!("saves.nothingToCopy").into()),
        What::Copy => {
            new = profiles::create(install, &change.name, Some(&place(ctx)?), ui)?;
            &new
        }
        What::Rename => {
            profiles::rename(install, &change.id, &change.name)?;
            &change.id
        }
        What::Select => &change.id,
    };
    profiles::set(install, id, true)?;
    Ok(profiles::by_id(install, id)?.name)
}

#[derive(Deserialize)]
struct Backups {
    restore: bool,
}

/// What `Show-SavePicker` shows.
fn list(ctx: &Ctx, restore: bool) -> Done<sources::List> {
    let place = place(ctx)?;
    let found = if restore {
        sources::backups(&place)
    } else {
        sources::others(&place, &Homes::of(ctx))
    };
    Ok(sources::show(place, restore, found))
}

#[derive(Deserialize)]
pub struct Choice {
    list: u64,
    item: usize,
}

pub fn from_list(ctx: &Ctx, ui: &dyn Ui, choice: &Choice) -> Done {
    let now = place(ctx)?;
    // The other launcher may have changed the profile while the list was open: a backup belongs to one of them.
    let picked = sources::picked(choice.list, choice.item).filter(|(place, ..)| *place == now);
    let (place, path, restore) = picked.ok_or_else(|| text!("saves.outdated"))?;
    let question = if restore {
        text!("save.restoreConfirm", &path.display())
    } else {
        text!("save.importConfirm", &path.display())
    };
    if ui.confirm(vec![question]) {
        import::run(&place, &path, restore, ui)?;
    }
    Ok(())
}

/// `Import-Save` and `Load-SavePreset` say more than the other tools when there is no game folder.
fn has_game(ctx: &Ctx) -> Done {
    title_id(ctx).ok_or_else(|| text!("saves.pickGame"))?;
    Ok(())
}

type Filter = (&'static str, &'static [&'static str]);

/// Lets the player pick a folder or a file and imports it, after a question when `ask` has one.
fn picked(
    ctx: &Ctx,
    ui: &dyn Ui,
    (what, title, filter): (Picked, Text, Option<Filter>),
    start: Option<PathBuf>,
    ask: impl Fn(&std::path::Path) -> Option<Text>,
) -> Done<Option<Text>> {
    let place = place(ctx)?;
    let path = ui.pick(Pick {
        what,
        title: Some(title),
        filter,
        start,
        name: None,
    });
    if let Some(path) = path
        && ask(&path).is_none_or(|question| ui.confirm(vec![question]))
    {
        import::run(&place, &path, false, ui)?;
    }
    Ok(None)
}

/// `Reset-GameSettings`: the game's own settings, those of its F10 menu included. The script looks only for the two main
/// engines. The other two write the same file, so this one waits for them as well.
pub fn reset_game(ctx: &Ctx, ui: &dyn Ui) -> Done {
    closed(text!("saves.close"))?;
    let file = place(ctx)?.here().join("settings.ini");
    if file.is_file() {
        patiently(|| fs::rename(&file, file.with_extension("ini.old")))?;
    }
    ui.say(Kind::Info, vec![text!("saves.gameReset")]);
    Ok(())
}
