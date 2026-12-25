//! What an assistant can look at. Every text that did not come from the launcher itself goes through `Reading`.

use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use serde_json::{Map, Value, json};

use super::rules::{World, named};
use super::{At, Found, Reply, settings};
use crate::hardware::{probe, rebar_report};
use crate::schema::schema;
use crate::text::Text;
use crate::{addons, fixes, launch, start, title};

pub fn status(at: &At) -> Reply {
    let ctx = at.ctx;
    let reading = at.reading()?;
    let state = if ctx.store.exists() {
        "ready"
    } else {
        "There is no jaxe.ini yet. The player has to open the launcher once, which makes it."
    };
    let settings = ctx.settings();
    let game = title::current(&ctx.install, &settings)
        .filter(|(dir, title)| dir.join(&title.exe).is_file());
    let missing = start::missing(ctx, &settings);
    let missing: Vec<_> = missing
        .iter()
        .map(|text| reading.text(&text.english()))
        .collect();
    Ok(json!({
        "jaxe": ctx.install.version(),
        "launcher": env!("CARGO_PKG_VERSION"),
        "folder": reading.text(&ctx.install.root.to_string_lossy()),
        "level": at.level.name(),
        "settings": state,
        "game": game.map(|(_, title)| title.exe),
        "running": !start::games(ctx).is_empty(),
        "starting": at.play.starting(),
        "can_start": missing.is_empty(),
        "missing": missing,
        "next_start": reading.text(&launch::preview(ctx).summary),
    })
    .into())
}

pub fn preview_launch(at: &At) -> Reply {
    let lines = launch::dry_run_lines(at.ctx, &at.ctx.settings());
    Ok(Found::Text(at.reading()?.text(&lines.join("\n"))))
}

/// Longer than the engine's check of the graphics card can take.
const CHECK: Duration = Duration::from_secs(40);

pub fn hardware(at: &At) -> Reply {
    let ctx = at.ctx;
    // Once for each server. The engine has the card for itself while the game runs.
    let is_free = !at.play.starting() && start::engines(ctx).is_empty();
    if is_free && !is_checked(at) {
        probe::start(ctx);
        let since = Instant::now();
        while !is_checked(at) && !at.stopped() && since.elapsed() < CHECK {
            thread::sleep(Duration::from_millis(50));
        }
    }
    let rebar = if is_checked(at) {
        at.reading()?.text(&rebar_report(ctx)).replace('\r', "")
    } else {
        "Not checked, as jaxe runs at the moment. Ask again when it does not.".to_owned()
    };
    let hardware = ctx.machine.get();
    let size = |gb: u32| (gb > 0).then_some(gb);
    let text = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let screen = ctx.machine.screen();
    Ok(json!({
        "graphics_card": text(&hardware.gpu),
        "generation": hardware.generation,
        "driver": text(&hardware.driver),
        "vram_gb": size(hardware.vram_gb),
        "processor": text(&hardware.cpu),
        "threads": size(hardware.threads),
        "ram_gb": size(hardware.ram_gb),
        "ram_notice": hardware.ram_notice.map(|key| named(key.to_owned(), key)),
        "screen": text(&format!("{}x{}", screen.width, screen.height)).filter(|_| screen.width > 0),
        "hdr_is_on": ctx.machine.hdr(),
        "resizable_bar": rebar,
    })
    .into())
}

/// Whether the engine's check of the graphics card is done.
fn is_checked(at: &At) -> bool {
    let facts = at.ctx.facts();
    facts.get("rebar").is_some_and(|fact| !fact.is_null())
}

pub fn fixes(at: &At) -> Reply {
    fixes::refresh(at.ctx);
    let facts = at.ctx.facts();
    let rows = facts.get("fixes").and_then(|fact| fact["rows"].as_array());
    let shown = rows
        .into_iter()
        .flatten()
        .filter(|row| row["hidden"] != true);
    let fixes: Vec<_> = shown
        .filter_map(|row| {
            let fix = schema().fixes.iter().find(|fix| row["key"] == fix.key)?;
            let text = |part: &str| named(format!("fix.{}.{part}", fix.key), "");
            let mut about = json!({
                "for": text("title"),
                "about": text("desc"),
                "state": row["state"],
            });
            if !fix.settings.is_empty() {
                let on = fix.settings.iter();
                let on = on.map(|(key, on, _)| (key.clone(), on.clone().into()));
                about["turned_on_by"] = on.collect::<Map<_, _>>().into();
            }
            if !fix.switches.is_empty() {
                let entries = fix.switches.iter();
                let entries = entries.map(|(name, value)| format!("{name}={value}"));
                about["entries_in_Extra"] = entries.collect::<Vec<_>>().into();
            }
            Some(about)
        })
        .collect();
    let mut answer = json!({
        "fixes": fixes,
        "states": "on: by the player. auto: on by itself for this PC. off. unavailable: not for this card or engine.",
        "how": format!(
            "Change the settings in `turned_on_by`, or put `entries_in_Extra` into the setting `Extra` beside what it \
             has. {} is a list: when it is there already, add to it with a comma.",
            schema().switch_lists.join(" and ")
        ),
    });
    if let Some(card) = facts.get("flicker").filter(|card| !card.is_null()) {
        let state = card["state"].as_str().unwrap_or_default();
        answer["flicker_protection"] = json!({
            "mode": card["mode"],
            "state": named(format!("shadow.{state}"), state),
            "how": "Only the player can change it, on the launcher's page Fixes.",
        });
    }
    Ok(answer.into())
}

pub fn mods(at: &At) -> Reply {
    addons::refresh(at.ctx);
    let facts = at.ctx.facts();
    let known = facts.get("addons").cloned().unwrap_or_default();
    let reading = at.reading()?;
    let of = |key: &str| {
        let all = known["mods"].as_array().into_iter().flatten();
        all.into_iter().find(|entry| entry["key"] == key)
    };
    let world = World::new(at.ctx, at.ctx.settings());
    let mods: Vec<_> = settings::places()
        .filter(|place| place.page == "Mods")
        .map(|place| {
            let mut row = json!({
                "key": place.key,
                "name": settings::name(&place),
                "value": world.shown(&place),
            });
            if let Some(known) = of(place.key) {
                let version = known["version"].as_str().unwrap_or_default();
                row["installed"] = if version.is_empty() {
                    Value::Null
                } else {
                    reading.text(version).into()
                };
                if let Some(why) = known["out"]["key"].as_str() {
                    row["stays_out_of_the_game"] = named(why.to_owned(), why).into();
                }
            }
            row
        })
        .collect();
    Ok(json!({ "mods": mods, "menu_key": known["menuKey"] }).into())
}

/// How many lines an answer has when it is not said, and at most.
const LINES: (u64, u64) = (200, 500);
/// The longest line that is given whole, in letters.
const LINE: usize = 600;
/// All of an answer, in letters. An assistant can only take so much at once.
const ALL: usize = 48_000;

pub fn log_arguments() -> Value {
    json!({ "properties": {
        "lines": {
            "type": "integer",
            "minimum": 1,
            "maximum": LINES.1,
            "default": LINES.0,
            "description": "How many lines.",
        },
        "skip": {
            "type": "integer",
            "minimum": 0,
            "default": 0,
            "description": "How many lines at the end to leave out, to read further back.",
        },
    } })
}

pub fn read_log(at: &At) -> Reply {
    let wanted = at.number("lines", 1..=LINES.1, LINES.0)?;
    let skip = at.number("skip", 0..=u64::from(u32::MAX), 0)?;
    let reading = at.reading()?;
    let run = reading
        .last_run(at.ctx)
        .map_err(|_| "The log cannot be read at the moment. Try again in some seconds.")?;
    let run = run.ok_or("There is no log: the game was never started from this install.")?;

    let all: Vec<&str> = run.text.lines().collect();
    let end = all.len().saturating_sub(skip as usize);
    let mut lines = vec![];
    let mut length = 0;
    for line in all[..end].iter().rev().take(wanted as usize) {
        let line = cut(line);
        length += line.len();
        if length > ALL && !lines.is_empty() {
            break;
        }
        lines.push(line);
    }
    lines.reverse();
    let first = end - lines.len();

    let changed = DateTime::<Local>::from(run.changed).format("%Y-%m-%d %H:%M");
    let mut text = format!("{}, last written {changed}\n", reading.text(&run.name));
    if !run.diagnosis.is_empty() {
        let why = run.diagnosis.iter().map(Text::english);
        let why = why.collect::<Vec<_>>().join("\n");
        text += &format!("The launcher says: {}\n", reading.text(&why));
    }
    text += &match lines.len() {
        0 => format!(
            "It has {} lines, and `skip` leaves out all of them.\n",
            all.len()
        ),
        _ => format!("Lines {} to {end} of {}:\n\n", first + 1, all.len()),
    };
    text += &lines.join("\n");
    if first > 0 && !lines.is_empty() {
        text += &format!(
            "\n\nFor the lines before these: \"skip\": {}.",
            all.len() - first
        );
    }
    Ok(Found::Text(text))
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(LINE) {
        Some((end, _)) => format!("{} [cut]", &line[..end]),
        None => line.to_owned(),
    }
}
