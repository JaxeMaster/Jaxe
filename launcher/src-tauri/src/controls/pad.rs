//! `pad.ini`, the game's F10 > Pad: the controller's buttons, its vibration and the dead zone of its sticks, as
//! `gameinput/padcfg.rs` of the engine reads and writes it.

use serde::Serialize;

use super::schema;

pub const LAYOUTS: [&str; 3] = ["auto", "xbox", "playstation"];
pub const STRONGEST: u32 = 200;
pub const WIDEST: u32 = 30;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pad {
    /// Whose names F10 shows.
    pub layout: &'static str,
    /// Percent.
    pub vibration: u32,
    /// Percent.
    pub dead_zone: u32,
    /// For each button the game gets, in the schema's order, the one on the controller that presses it.
    pub buttons: Vec<&'static str>,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            layout: LAYOUTS[0],
            vibration: 100,
            dead_zone: 0,
            buttons: schema().pad.iter().map(|b| b.id.as_str()).collect(),
        }
    }
}

fn place(id: &str) -> Option<usize> {
    schema().pad.iter().position(|button| button.id == id)
}

fn percent(value: &str) -> Option<u32> {
    value.trim_end_matches('%').parse().ok()
}

/// The start of the file the engine writes.
const NOTE: &str = "; jaxe: ";

/// Whether writing the file anew would lose something of the player's: a comment, or a line the engine leaves out.
pub fn has_more(text: &str) -> bool {
    let read = Pad::read(text);
    text.lines().map(str::trim).any(|line| {
        let line = line.to_ascii_lowercase();
        let (name, value) = line.split_once('=').unwrap_or((&line, ""));
        let value = value.trim();
        let counts = match name.trim() {
            "layout" => LAYOUTS.contains(&value),
            "vibration" | "dead_zone" => percent(value).is_some(),
            // The engine takes none of them when two are the same.
            name => place(name).is_some_and(|target| read.buttons[target] == value),
        };
        !(line.is_empty() || line.starts_with(NOTE) || counts)
    })
}

impl Pad {
    pub fn read(text: &str) -> Self {
        let mut pad = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with([';', '#']) {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            match name.as_str() {
                "layout" => {
                    let known = LAYOUTS.into_iter().find(|own| *own == value);
                    pad.layout = known.unwrap_or(pad.layout);
                }
                "vibration" => {
                    pad.vibration = percent(&value).map_or(pad.vibration, |n| n.min(STRONGEST))
                }
                "dead_zone" => {
                    pad.dead_zone = percent(&value).map_or(pad.dead_zone, |n| n.min(WIDEST))
                }
                _ => {
                    if let (Some(target), Some(source)) = (place(&name), place(&value)) {
                        pad.buttons[target] = &schema().pad[source].id;
                    }
                }
            }
        }
        // Two buttons bound to one: the engine leaves them all as they are on the controller.
        let has_all = schema()
            .pad
            .iter()
            .all(|b| pad.buttons.contains(&b.id.as_str()));
        if !has_all {
            pad.buttons = Self::default().buttons;
        }
        pad
    }

    pub fn write(&self) -> String {
        let mut text = format!("{NOTE}F10 > Pad. <button the game gets> = <button on the pad>.\n");
        text.push_str(&format!("layout = {}\n", self.layout));
        text.push_str(&format!("vibration = {}\n", self.vibration));
        text.push_str(&format!("dead_zone = {}\n", self.dead_zone));
        for (button, source) in schema().pad.iter().zip(&self.buttons) {
            text.push_str(&format!("{} = {source}\n", button.id));
        }
        text
    }

    /// The game's `target` from the controller's `source`. The button that had it gets the old one, so none is lost.
    pub fn swap(&mut self, target: &str, source: &str) -> Option<()> {
        let (target, source) = (place(target)?, &schema().pad[place(source)?].id);
        let other = self.buttons.iter().position(|own| own == source)?;
        self.buttons.swap(target, other);
        Some(())
    }
}
