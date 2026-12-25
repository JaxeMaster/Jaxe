//! What the player does with the files of their themes.

use std::fs;
use std::sync::Arc;

use serde::Serialize;
use serde_json::{Map, Value};

use super::content::{check, fresh, merge, write};
use super::current;
use super::folder::{Folder, Found, LARGEST, ThemeFile, read_file, read_theme};
use super::names::copy_of;
use super::recycle::recycle;
use super::values::{self, LARGEST_IMAGE, Picture};
use crate::ctx::Ctx;
use crate::files::write_whole;
use crate::open;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Picked, Question, Stop, Ui};

const FILTER: (&str, &[&str]) = ("JSON", &["json"]);

fn find(folder: &Folder, id: &str) -> Done<Found> {
    Ok(folder.find(id).ok_or_else(|| text!("themes.gone"))?)
}

pub fn read(ctx: &Ctx, id: &str) -> Done<ThemeFile> {
    let file = find(&Folder::of(&ctx.install), id)?;
    Ok(read_theme(&file.path, false, id)?)
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Saved {
    /// Another one than before when the file was gone. `None` when it was not saved: the player has to choose first.
    pub id: Option<String>,
    /// The parts that somebody else changed meanwhile, such as `colors.bg`.
    pub clashes: Vec<String>,
    /// The error somebody made in the file meanwhile.
    pub problem: Option<Text>,
}

impl Saved {
    fn as_id(id: String) -> Self {
        Self {
            id: Some(id),
            ..Self::default()
        }
    }
}

/// Saves what the editor changed, and only that: the file may have more than this version knows, and somebody may have
/// changed other parts of it meanwhile. `over`: also where both changed the same.
pub fn save(
    ctx: &Ctx,
    id: Option<&str>,
    was: &Map<String, Value>,
    now: Map<String, Value>,
    over: bool,
) -> Done<Saved> {
    let now = check(&now.into(), "")?;
    // As it was written then: the editor still has a name the way it was typed.
    let was = &check(&was.clone().into(), "")?.all;
    if !now.notes.is_empty() {
        return Err(Stop::Failed(now.notes));
    }
    let folder = Folder::of(&ctx.install);
    let _lock = folder.lock()?;
    let Some(file) = id.and_then(|id| folder.find(id)) else {
        let content = small_enough(write(&fresh(&now)))?;
        return Ok(Saved::as_id(folder.add(&now.name, &content)?));
    };
    let read = match read_theme(&file.path, false, &file.id) {
        Ok(read) => read,
        Err(_) if over => {
            write_whole(&file.path, &small_enough(write(&fresh(&now)))?)?;
            return Ok(Saved::as_id(file.id));
        }
        Err(problem) => {
            return Ok(Saved {
                problem: Some(problem),
                ..Saved::default()
            });
        }
    };
    let before = read.json.value.as_object().cloned().unwrap_or_default();
    let mut doc = before.clone();
    let clashes = merge(&mut doc, &read.theme, was, &now.all);
    if !clashes.is_empty() && !over {
        return Ok(Saved {
            clashes,
            ..Saved::default()
        });
    }
    // Writing it again would only lose the player's comments.
    if doc != before {
        write_whole(&file.path, &small_enough(write(&doc))?)?;
    }
    Ok(Saved::as_id(file.id))
}

fn small_enough(content: Vec<u8>) -> Result<Vec<u8>, Text> {
    if content.len() > LARGEST {
        return Err(text!("themes.large", &(LARGEST >> 20)));
    }
    Ok(content)
}

pub fn rename(ctx: &Ctx, id: &str, name: &str) -> Done {
    let folder = Folder::of(&ctx.install);
    let _lock = folder.lock()?;
    let file = find(&folder, id)?;
    let read = read_theme(&file.path, false, id)?;
    Ok(write_whole(&file.path, &read.renamed(name))?)
}

/// A new file with the same content under the next free name. Returns its id.
pub fn duplicate(ctx: &Ctx, id: &str) -> Done<String> {
    let read = read(ctx, id)?;
    let name = copy_of(&read.theme.name, |name| current::is_named(ctx, name));
    let folder = Folder::of(&ctx.install);
    let _lock = folder.lock()?;
    Ok(folder.add(&name, &read.renamed(&name))?)
}

/// Takes over a file from anywhere, as it is, and turns the theme on.
pub fn import(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done<Option<Text>> {
    let pick = Pick {
        title: Some(text!("themes.import")),
        filter: Some(FILTER),
        ..Pick::default()
    };
    let path = ui.pick(pick).ok_or(Stop::Cancelled)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let read = read_theme(&path, true, &stem)?;
    let mut name = read.theme.name.clone();
    if read.theme.has_css()
        && ui.ask(Question {
            kind: Kind::Warning,
            lines: vec![
                text!("themes.importCss", &name),
                text!("themes.importCssAsk"),
            ],
            // The first is the one Enter presses.
            buttons: vec![text!("themes.importNo"), text!("portable.in")],
        }) != Some(1)
    {
        return Err(Stop::Cancelled);
    }
    if current::is_named(ctx, &name) {
        name = copy_of(&name, |name| current::is_named(ctx, name));
    }
    let has_name = read.json.value["name"] == name.as_str();
    let content = if has_name {
        read.text.into_bytes()
    } else {
        read.renamed(&name)
    };
    let folder = Folder::of(&ctx.install);
    let id = {
        let _lock = folder.lock()?;
        folder.add(&name, &content)?
    };
    current::turn_on(ctx, &id)?;
    Ok(Some(text!("themes.imported", &name)))
}

/// A copy of the file, with whatever is in it.
pub fn export(ctx: &Ctx, ui: &dyn Ui, id: &str) -> Done<Option<Text>> {
    let file = find(&Folder::of(&ctx.install), id)?;
    let pick = Pick {
        what: Picked::Save,
        title: Some(text!("themes.export")),
        filter: Some(FILTER),
        name: Some(format!("{id}.json")),
        ..Pick::default()
    };
    let to = ui.pick(pick).ok_or(Stop::Cancelled)?;
    // After the dialog, which can stay open for long.
    write_whole(&to, &read_file(&file.path, false, LARGEST)?)?;
    Ok(Some(text!("themes.exported", &to.display())))
}

pub fn delete(ctx: &Ctx, ui: &dyn Ui, id: &str) -> Done<Option<Text>> {
    let file = find(&Folder::of(&ctx.install), id)?;
    // A file with an error is known by its own name only.
    let name = read_theme(&file.path, false, id).map_or(id.to_owned(), |read| read.theme.name);
    if !ui.confirm(vec![text!("themes.deleteAsk", &name)]) {
        return Err(Stop::Cancelled);
    }
    recycle(&file.path)?;
    current::removed(ctx, id);
    Ok(Some(text!("themes.deleted", &name)))
}

/// A picture the player picks, as a theme holds it. `None` when they pick none.
pub fn image(ctx: &Ctx) -> Done<Option<String>> {
    let pick = Pick {
        title: Some(text!("themes.imagePick")),
        filter: Some((
            "PNG, JPEG, WebP, GIF",
            &["png", "jpg", "jpeg", "webp", "gif"],
        )),
        ..Pick::default()
    };
    let Some(path) = ctx.pick(pick) else {
        return Ok(None);
    };
    let large = || text!("themes.imageLarge", &(LARGEST_IMAGE >> 20));
    if fs::metadata(&path)?.len() > LARGEST_IMAGE as u64 {
        return Err(large().into());
    }
    let bytes = read_file(&path, true, LARGEST_IMAGE)?;
    let image = values::image(&bytes).map_err(|problem| match problem {
        Picture::Large => large(),
        Picture::Other => text!("themes.imageOther"),
    })?;
    Ok(Some(image))
}

pub fn open_folder(ctx: &Ctx) -> Done {
    let folder = Folder::of(&ctx.install);
    fs::create_dir_all(folder.path())?;
    Ok(open::folder(folder.path()).map_err(|_| text!("app.openFailed"))?)
}
