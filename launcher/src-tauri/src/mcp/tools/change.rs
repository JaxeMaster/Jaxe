//! Changing settings: what the player could pick in the window, by the same rules, and all of it or nothing.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::rules::{self, Changes, Use, World, choice_name, find, megabytes, own_changes, picked};
use super::settings::{BUSY, NO_FILE, add_use, current, name, place_of, places, visible};
use super::{At, Reply, short, switches};
use crate::reports::Reading;
use crate::schema::{Place, schema};
use crate::store::SaveError;

const NEXT_START: &str = "Settings of the game count from its next start.";

pub fn change_arguments() -> Value {
    json!({
        "properties": {
            "changes": {
                "type": "array",
                "minItems": 1,
                "description": "The settings to change, in any order.",
                "items": {
                    "type": "object",
                    "properties": {
                        "key": { "type": "string", "description": "The key of the setting." },
                        "value": {
                            "type": "string",
                            "description": "One of the values `get_setting` lists for it, written the same.",
                        },
                    },
                    "required": ["key", "value"],
                    "additionalProperties": false,
                },
            },
        },
        "required": ["changes"],
    })
}

/// A setting and the value it should get.
struct Wish {
    place: Place<'static>,
    value: String,
}

pub fn change(at: &At) -> Reply {
    let wishes = wishes(at.arguments)?;
    Edit::begin(at)?.pick(&wishes)?.save(at)
}

fn wishes(arguments: &Map<String, Value>) -> Result<Vec<Wish>, String> {
    const FORM: &str =
        "`changes` has to be a list like [{\"key\": \"Upscaler\", \"value\": \"XeSS\"}].";
    let list = arguments.get("changes").and_then(Value::as_array);
    let list = list.filter(|list| !list.is_empty()).ok_or(FORM)?;
    let mut wishes: Vec<Wish> = vec![];
    for change in list {
        let text = |name: &str| change.get(name).and_then(Value::as_str);
        let (Some(key), Some(value)) = (text("key"), text("value")) else {
            return Err(format!("{FORM} Key and value are both strings."));
        };
        let place = place_of(key)?;
        if wishes.iter().any(|wish| wish.place.key == place.key) {
            return Err(format!(
                "`{}` is in the list twice. Name it once.",
                place.key
            ));
        }
        let value = value.trim().to_owned();
        wishes.push(Wish { place, value });
    }
    Ok(wishes)
}

pub fn reset_arguments() -> Value {
    json!({
        "properties": {
            "keys": {
                "type": "array",
                "minItems": 1,
                "items": { "type": "string" },
                "description": "The keys of the settings.",
            },
        },
        "required": ["keys"],
    })
}

pub fn reset(at: &At) -> Reply {
    let keys = at.arguments.get("keys").and_then(Value::as_array);
    let keys: Option<Vec<_>> = keys.and_then(|keys| keys.iter().map(Value::as_str).collect());
    let keys = keys
        .filter(|keys| !keys.is_empty())
        .ok_or("`keys` has to be a list of keys like [\"Upscaler\", \"FrameRate\"].")?;
    let places = keys.into_iter().map(place_of);
    let places = places.collect::<Result<Vec<_>, _>>()?;
    let mut edit = Edit::begin(at)?;
    for place in places {
        if ["Theme", "Language"].contains(&place.key) {
            return Err(format!(
                "`{0}` is the player's taste and has no default. Use `change_settings` for it.",
                place.key
            ));
        }
        let changes = match place.kind {
            "text" => edit.switches("")?,
            _ => own_changes(&place, place.base),
        };
        edit.take(changes);
    }
    edit.save(at)
}

/// Changes on their way into the file.
struct Edit {
    before: World,
    /// What the settings will be.
    after: World,
    changes: BTreeMap<String, String>,
    reading: Reading,
}

impl Edit {
    fn begin(at: &At) -> Result<Self, String> {
        // The window locks its settings meanwhile too: the start works with those it has read.
        if at.play.starting() {
            return Err(
                "The game is starting, and its settings are locked until it runs. Try again then."
                    .to_owned(),
            );
        }
        let (settings, note) = current(at)?;
        if let Some(note) = note {
            return Err(format!("Nothing was changed. {note}"));
        }
        Ok(Self {
            before: World::new(at.ctx, settings.clone()),
            after: World::new(at.ctx, settings),
            changes: BTreeMap::new(),
            reading: at.reading()?,
        })
    }

    fn take(&mut self, changes: Changes) {
        self.after.change(&changes);
        let changes = changes.into_iter();
        self.changes
            .extend(changes.map(|(key, value)| (key.to_owned(), value)));
    }

    /// Picks each value as the player would in the window, whatever their order in the list. One can need another one
    /// first, and one can move another one that then has to be picked again.
    fn pick(mut self, wishes: &[Wish]) -> Result<Self, String> {
        let mut own = BTreeMap::new();
        let mut left: Vec<_> = wishes.iter().collect();
        for _ in 0..2 {
            self.pick_each(left, &mut own)?;
            let holds = |wish: &&Wish| {
                let own: &Changes = &own[wish.place.key];
                let mut own = own.iter();
                own.all(|(key, value)| self.changes.get(*key) == Some(value))
            };
            left = wishes.iter().filter(|wish| !holds(wish)).collect();
            if left.is_empty() {
                return Ok(self);
            }
        }
        let keys: Vec<_> = left.iter().map(|wish| wish.place.key).collect();
        Err(format!(
            "Nothing was changed. `{}` cannot have this value together with the others: one of them sets it too. Leave \
             one of the two out.",
            keys.join("`, `")
        ))
    }

    fn pick_each<'a>(
        &mut self,
        mut left: Vec<&'a Wish>,
        own: &mut BTreeMap<&'a str, Changes>,
    ) -> Result<(), String> {
        while !left.is_empty() {
            let mut refused = vec![];
            let mut later = vec![];
            for wish in &left {
                match self.changes_for(wish) {
                    Ok((picked, changes)) => {
                        self.take(changes);
                        own.insert(wish.place.key, picked);
                    }
                    Err(why) => {
                        refused.push(why);
                        later.push(*wish);
                    }
                }
            }
            if later.len() == left.len() {
                refused.insert(0, "Nothing was changed.".to_owned());
                return Err(refused.join("\n"));
            }
            left = later;
        }
        Ok(())
    }

    /// What the wish changes in its own setting, and that with all that goes with it.
    fn changes_for(&self, wish: &Wish) -> Result<(Changes, Changes), String> {
        let Wish { place, value } = wish;
        let key = place.key;
        match self.after.usable(place) {
            Use::Works => {}
            Use::NoEffect(why) | Use::Hidden(why) => {
                return Err(format!("`{key}` cannot be changed now: {why}"));
            }
        }
        if place.kind == "text" {
            let changes = self.switches(value)?;
            return Ok((changes.clone(), changes));
        }
        let choices = self.after.choices(place);
        // Its name in the window, or a language's: `Deutsch` or `German` for `Deutsch (German)`.
        let by_name = || {
            let own = rules::label_of(value).filter(|_| key == "Language");
            let end = format!("({})", value.to_lowercase());
            let mut all = choices.iter();
            all.find(|choice| {
                rules::same(&choice_name(place, choice), value)
                    || own == Some(choice)
                    || (key == "Language" && choice.to_lowercase().ends_with(&end))
            })
            .map(ToString::to_string)
        };
        let by_hand = || megabytes(value).filter(|_| key == "StreamBudget");
        let choice = find(&choices, value).map(str::to_owned);
        let choice = choice.or_else(by_name).or_else(by_hand);
        let changes = choice.map(|choice| {
            (
                own_changes(place, &choice),
                picked(place, &choice, &self.after.settings),
            )
        });
        // The store has the last word, and says no more than no.
        let is_accepted = |changes: &Changes| {
            let mut all = changes.iter();
            all.all(|(key, value)| schema().accept(key, value).is_some())
        };
        changes
            .filter(|(_, changes)| is_accepted(changes))
            .ok_or_else(|| {
                let also = if key == "StreamBudget" {
                    ", or another amount like `2050 MB`"
                } else {
                    ""
                };
                let choices: Vec<_> = choices.iter().map(|c| format!("`{c}`")).collect();
                format!(
                    "`{key}` cannot be `{}`. Its values are {}{also}.",
                    short(value),
                    choices.join(", ")
                )
            })
    }

    fn switches(&self, value: &str) -> Result<Changes, String> {
        let old = self.before.settings.get("Extra");
        let new = switches::written(old, value, &self.reading)?;
        Ok(vec![("Extra", new)])
    }

    fn save(self, at: &At) -> Reply {
        let rows = places().filter(|place| {
            self.changes.contains_key(place.key)
                && !rules::same(&self.before.saved(place), &self.after.saved(place))
        });
        let changed: Vec<_> = rows
            .map(|place| {
                let value = |world: &World| visible(&place, world.saved(&place), &self.reading);
                let mut row = json!({
                    "key": place.key,
                    "name": name(&place),
                    "old": value(&self.before),
                    "new": value(&self.after),
                });
                add_use(&mut row, &self.after, &place);
                row
            })
            .collect();
        let saved = at.ctx.store.save(&self.changes, |_| false);
        saved.map_err(|why| {
            let why = match why {
                SaveError::Missing => NO_FILE,
                SaveError::Busy => BUSY,
                SaveError::Refused => "The launcher does not accept one of the values.",
                SaveError::Failed => "jaxe.ini could not be written.",
            };
            format!("Nothing was changed. {why}")
        })?;
        let note = if changed.is_empty() {
            "Nothing changed: the settings had these values already."
        } else {
            NEXT_START
        };
        Ok(json!({ "changed": changed, "note": note }).into())
    }
}
