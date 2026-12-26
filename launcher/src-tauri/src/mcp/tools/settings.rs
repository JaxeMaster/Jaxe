//! Finding and reading settings: the rows of the window, with the window's names, texts and rules.

use std::fmt::Write;

use serde_json::{Map, Value, json};

use super::rules::{Use, World, choice_name, named};
use super::switches::{self, PRIVATE};
use super::{At, Reply, short};
use crate::neural::gone;
use crate::reports::Reading;
use crate::schema::{Place, schema};
use crate::settings::Settings;
use crate::store::SaveError;
use crate::text;

pub const NO_FILE: &str = "There is no jaxe.ini yet, so these are the defaults. The player has to open the launcher once: \
                       it picks settings for this PC and makes the file.";
const NOT_READABLE: &str = "jaxe.ini cannot be read. The player has to look what keeps it.";
pub const BUSY: &str = "Another program is using jaxe.ini. Try again in some seconds.";
/// How many settings an answer to a wrong name offers.
const OFFERED: usize = 6;

/// Every setting an assistant sees: the rows, and the switch the window has at its Play button.
pub fn places() -> impl Iterator<Item = Place<'static>> {
    static ON_OFF: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| vec!["On".to_owned(), "Off".to_owned()]);
    let at_play = Place {
        page: "Play",
        section: "Play",
        key: "CheckUpdatesOnPlay",
        kind: "toggle",
        base: "Off",
        choices: &ON_OFF,
    };
    schema().places().chain([at_play])
}

fn pages() -> Vec<&'static str> {
    let mut pages: Vec<_> = places().map(|place| place.page).collect();
    pages.dedup();
    pages
}

pub fn name(place: &Place) -> String {
    if place.key == "CheckUpdatesOnPlay" {
        return "Check for updates at every start".to_owned();
    }
    named(format!("lbl.{}", place.key), place.key)
}

pub fn help(place: &Place) -> String {
    if place.key == "CheckUpdatesOnPlay" {
        return text!("ui.checkOnPlayTip").english();
    }
    named(format!("help.{}", place.key), "")
}

/// Words the window's search also finds these rows by.
fn other_words(key: &str) -> &'static str {
    match key {
        "LensEffects" => "starburst streaks ghosts bloom flare glare precision exposure",
        "AmdNrQuickNr" => "dlss 5 dlss5 mochi amd-nr",
        "Resolution" => "ultrawide",
        _ => "",
    }
}

/// Everything a search looks through, in lower case.
fn words_of(place: &Place) -> String {
    [
        place.key,
        &name(place),
        place.page,
        place.section,
        other_words(place.key),
        &help(place),
    ]
    .join(" ")
    .to_lowercase()
}

pub fn place_of(key: &str) -> Result<Place<'static>, String> {
    let key = key.trim();
    if key.eq_ignore_ascii_case("Ultrawide") {
        return Err("The ultrawide sizes are values of `Resolution`: change that one.".to_owned());
    }
    if let Some(place) = places().find(|place| place.key.eq_ignore_ascii_case(key)) {
        return Ok(place);
    }
    let mut why = format!("There is no setting `{}`.", short(key));
    let wanted = key.to_lowercase();
    let is_near = |name: &str| {
        let name = name.to_lowercase();
        name.contains(&wanted) || wanted.contains(&name)
    };
    let near = places()
        .filter(|place| !wanted.is_empty() && (is_near(place.key) || is_near(&name(place))));
    let near: Vec<_> = near.take(OFFERED).map(|place| place.key).collect();
    if !near.is_empty() {
        let _ = write!(why, " Settings with a similar name: {}.", near.join(", "));
    }
    why.push_str(" `list_settings` with `search` finds settings by a word.");
    Err(why)
}

/// The settings as the file has them, and what has to be said about them. The defaults are never taken for the
/// player's.
pub fn current(at: &At) -> Result<(Settings, Option<&'static str>), String> {
    match at.ctx.store.current() {
        Ok(settings) => Ok((settings, None)),
        Err(SaveError::Missing) => Ok((at.ctx.settings(), Some(NO_FILE))),
        Err(error) => Err(unreadable(&error).to_owned()),
    }
}

pub fn unreadable(error: &SaveError) -> &'static str {
    match error {
        SaveError::Busy => BUSY,
        _ => NOT_READABLE,
    }
}

/// A value as an assistant may see it. All but the switches are choices of the launcher's own.
pub fn visible(place: &Place, value: String, reading: &Reading) -> String {
    match place.kind {
        "text" => switches::shown(&value, reading),
        _ => value,
    }
}

/// Adds why a setting does nothing now, if it does not.
pub fn add_use(to: &mut Value, world: &World, place: &Place) {
    match world.usable(place) {
        // It can be changed, so this is no reason of `usable`.
        Use::Works if gone(place.key, world.settings.get(place.key)).is_some() => {
            to["no_effect"] = text!("neural.nativeGone").english().into();
        }
        Use::Works => {}
        Use::NoEffect(why) => to["no_effect"] = why.into(),
        Use::Hidden(why) => to["hidden"] = why.into(),
    }
}

pub fn list_arguments() -> Value {
    json!({ "properties": {
        "page": {
            "type": "string",
            "enum": pages(),
            "description": "Only the settings of this page of the launcher.",
        },
        "search": {
            "type": "string",
            "description": "Only settings that have all of these words in their key, name or explanation, for example \
                            \"shadow distance\".",
        },
        "changed_only": {
            "type": "boolean",
            "description": "Only settings that are not at their default.",
        },
    } })
}

pub fn list(at: &At) -> Reply {
    let page = at.text("page")?.map(page_of).transpose()?;
    let search = at.text("search")?.unwrap_or_default().to_lowercase();
    let changed_only = at.flag("changed_only")?;
    let (settings, note) = current(at)?;
    let world = World::new(at.ctx, settings);
    let reading = at.reading()?;
    let fits = |place: &Place| {
        page.is_none_or(|page| page == place.page)
            && (!changed_only || world.is_changed(place))
            && (search.is_empty() || {
                let all = words_of(place);
                search.split_whitespace().all(|word| all.contains(word))
            })
    };
    let settings: Vec<_> = places()
        .filter(fits)
        .map(|place| {
            let mut row = json!({
                "key": place.key,
                "name": name(&place),
                "page": place.page,
                "value": visible(&place, world.shown(&place), &reading),
            });
            if world.is_changed(&place) {
                row["default"] = place.base.into();
            }
            add_use(&mut row, &world, &place);
            row
        })
        .collect();
    let mut answer = json!({ "count": settings.len(), "settings": settings });
    if let Some(note) = note {
        answer["note"] = note.into();
    } else if answer["count"] == 0 {
        answer["note"] = "No setting fits. Try one word, or leave the filters out.".into();
    }
    Ok(answer.into())
}

fn page_of(wanted: &str) -> Result<&'static str, String> {
    let pages = pages();
    let page = pages
        .iter()
        .find(|page| page.eq_ignore_ascii_case(wanted.trim()));
    page.copied().ok_or_else(|| {
        format!(
            "There is no page `{}` with settings. The pages are: {}.",
            short(wanted),
            pages.join(", ")
        )
    })
}

pub fn get_arguments() -> Value {
    json!({
        "properties": {
            "key": { "type": "string", "description": "The key of the setting, as `list_settings` has it." },
        },
        "required": ["key"],
    })
}

pub fn get(at: &At) -> Reply {
    let place = place_of(at.needed("key")?)?;
    let (settings, note) = current(at)?;
    let world = World::new(at.ctx, settings);
    let reading = at.reading()?;
    let mut answer = json!({
        "key": place.key,
        "name": name(&place),
        "page": place.page,
        "section": place.section,
        "value": visible(&place, world.shown(&place), &reading),
        "default": place.base,
        "changed": world.is_changed(&place),
        "help": help(&place),
    });
    if place.kind == "text" {
        answer["format"] = format!(
            "NAME=value entries with ; between them. Setting it replaces the whole list, so send the entries that \
             should stay too. One shown as {PRIVATE} is private: send it as it is and it stays. Entries that name \
             files, folders or addresses are only for the player, in the launcher's window."
        )
        .into();
        let known = schema().switches.iter();
        let known = known.map(|switch| format!("{}={}", switch.name, switch.example));
        answer["known_switches"] = known.collect::<Vec<_>>().into();
    } else {
        let choices = world.choices(&place);
        let names = choices.iter().filter_map(|choice| {
            let name = choice_name(&place, choice);
            (name != **choice).then(|| (choice.to_string(), Value::from(name)))
        });
        let names: Map<_, _> = names.collect();
        answer["choices"] = json!(choices);
        if !names.is_empty() {
            answer["names_of_choices"] = names.into();
        }
    }
    add_use(&mut answer, &world, &place);
    if let Some(note) = note {
        answer["note"] = note.into();
    }
    Ok(answer.into())
}
