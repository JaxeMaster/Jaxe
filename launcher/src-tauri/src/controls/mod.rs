//! The game's own controls: which keys and mouse buttons do what (`bindings.ini`), and which button of the controller
//! (`pad.ini`). The game reads both once at its start and writes them from its F10 menu, so they only change while it is
//! closed.

mod file;
mod keys;
mod pad;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::files::{is_busy, stamp, write_new, write_whole};
use crate::ini::decode_text;
use crate::ui::{Done, Stop};
use crate::{launch, saves, shaders, text, title};
use file::Binding;
use pad::Pad;

/// Names another file for the keys, in Advanced switches.
pub const OWN_FILE: &str = "JAXE_MNK_BINDINGS";
/// More keys for one control are not needed, and would not fit its row.
const MOST_KEYS: usize = 6;
/// Of the lines the game does not take, this many are shown.
const MOST_PROBLEMS: usize = 5;

/// `schema/controls.json`, made from the engine's source by `pnpm sync`.
struct Schema {
    /// Every control in the order of F10, with the keys it has at first.
    defaults: Vec<(String, Vec<Binding>)>,
    pad: Vec<Button>,
}

#[derive(Deserialize)]
struct Button {
    id: String,
}

impl Schema {
    /// The control's own spelling. The engine does not mind the case.
    fn control(&self, name: &str) -> Option<&'static str> {
        let found = schema().defaults.iter().map(|(own, _)| own.as_str());
        found.into_iter().find(|own| own.eq_ignore_ascii_case(name))
    }
}

fn schema() -> &'static Schema {
    static SCHEMA: LazyLock<Schema> = LazyLock::new(|| {
        #[derive(Deserialize)]
        struct Raw {
            controls: Vec<(String, Vec<String>)>,
            pad: Vec<Button>,
        }
        let raw = include_str!("../../../schema/controls.json");
        let Raw { controls, pad } = serde_json::from_str(raw).expect("made by pnpm sync");
        let codes = |names: Vec<String>| {
            names
                .iter()
                .map(|name| Binding::plain(keys::key(name).expect("a key")))
                .collect()
        };
        let defaults = controls
            .into_iter()
            .map(|(name, names)| (name, codes(names)));
        Schema {
            defaults: defaults.collect(),
            pad,
        }
    });
    &SCHEMA
}

/// The file with the keys, as the engine's `bindings_path` finds it.
pub fn bindings(ctx: &Ctx) -> PathBuf {
    // Working out a start only for this is not worth it when nothing names one.
    let named = ctx.settings().get("Extra").to_ascii_uppercase();
    if named.contains("MNK_BINDINGS")
        && let Some(own) = launch::preview(ctx).env.get(OWN_FILE)
        && !own.is_empty()
    {
        return ctx.install.root.join(own);
    }
    let beside = ctx.install.bindings();
    if beside.is_file() {
        return beside;
    }
    ctx.install.shared().join("bindings.ini")
}

/// The selected game's `pad.ini`, beside its settings.
fn pad_file(ctx: &Ctx) -> Option<PathBuf> {
    let (_, title) = title::current(&ctx.install, &ctx.settings())?;
    let id = title.id;
    let is_plain = (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
    is_plain.then(|| saves::data_root(ctx).join(id).join("pad.ini"))
}

fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The engine reads UTF-8 without a mark at the start.
fn is_plain(bytes: &[u8]) -> bool {
    !bytes.starts_with(b"\xef\xbb\xbf") && std::str::from_utf8(bytes).is_ok()
}

/// What the engine reads of a `pad.ini`: nothing when it is not UTF-8.
fn pad_text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap_or_default()
}

/// What is written where there is no file, and by a reset: every control with its first keys.
fn fresh() -> String {
    let text = "# Mouse & Keyboard settings and key bindings for jaxe.\n\
         # Change them in the launcher (Controls), in the game (F10 -> Controls) or here.\n\
         # Several keys for an action are separated by commas. # starts a comment.\n";
    let all = schema().defaults.iter().map(|(name, keys)| {
        let name = schema().control(name).expect("one of them");
        (name, keys.clone())
    });
    file::with_changes(text, &all.collect())
}

#[derive(Serialize)]
struct Problem {
    line: usize,
    text: String,
}

/// The fact `controls`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Controls {
    /// The file cannot be read now.
    unreadable: bool,
    /// Plain names or name:scan for exact positions.
    keys: BTreeMap<&'static str, Vec<String>>,
    /// Labels for exact positions and unnamed keys in the current layout.
    printed: BTreeMap<String, String>,
    /// Lines the game does not take. It then uses its first keys for everything.
    problems: Vec<Problem>,
    /// Saved in a way the game does not read.
    encoding: bool,
    enabled: bool,
    sensitivity: f32,
    invert_y: bool,
    auto_center: &'static str,
    menu_mouse: bool,
    /// None without a game.
    pad: Option<Pad>,
}

fn look(ctx: &Ctx) -> Controls {
    let bytes = read_file(&bindings(ctx));
    let unreadable = bytes.is_err();
    let bytes = bytes.ok().flatten();
    let encoding = bytes.as_deref().is_some_and(|bytes| !is_plain(bytes));
    let read = file::read(&bytes.map_or_else(fresh, |bytes| decode_text(&bytes)));
    let printed = read
        .keys
        .values()
        .flatten()
        .filter(|k| k.scan != 0 || keys::name(k.vk).starts_with("0x"))
        .filter_map(|k| Some((k.id(), keys::printed(k.vk, k.scan)?)));
    let shorten = |text: String| text.chars().take(80).collect();
    let pad = pad_file(ctx).map(|path| {
        let bytes = read_file(&path).ok().flatten().unwrap_or_default();
        Pad::read(pad_text(&bytes))
    });
    Controls {
        unreadable,
        printed: printed.collect(),
        encoding,
        enabled: read.mouse.enabled,
        sensitivity: read.mouse.sensitivity,
        invert_y: read.mouse.invert_y,
        auto_center: read.mouse.auto_center,
        menu_mouse: read.mouse.menu_mouse,
        problems: read
            .problems
            .into_iter()
            .take(MOST_PROBLEMS)
            .map(|(line, text)| Problem {
                line,
                text: shorten(text),
            })
            .collect(),
        keys: read
            .keys
            .iter()
            .map(|(name, keys)| (*name, keys.iter().map(Binding::id).collect()))
            .collect(),
        pad,
    }
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(ctx: &Arc<Ctx>) {
    ctx.fact("controls", &look(ctx));
}

/// One change at a time, from what is on the disk then.
static CHANGING: Mutex<()> = Mutex::new(());

/// The running game has read the files, and would write over them.
fn check_closed() -> Done {
    match shaders::idle() {
        true => Ok(()),
        false => Err(text!("controls.running").into()),
    }
}

fn written(path: &Path, content: &str) -> Done {
    write_whole(path, content.as_bytes()).map_err(|error| match is_busy(&error) {
        true => text!("controls.busy").into(),
        false => error.into(),
    })
}

/// Keeps a copy beside the file, as the engine does before an import.
fn keep_copy(path: &Path, bytes: &[u8]) -> Done {
    let stamp = stamp();
    for i in 1.. {
        let more = if i == 1 {
            String::new()
        } else {
            format!("-{i}")
        };
        match write_new(
            &path.with_extension(format!("backup-{stamp}{more}.ini")),
            bytes,
        ) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            done => return Ok(done?),
        }
    }
    unreachable!("some number is free")
}

/// Writes the keys' file with what `change` makes of it. `anew`: also a file the game does not take, and with a copy of
/// the old one. In such a file any other change would do nothing, so the player has it repaired first.
fn edit(
    ctx: &Ctx,
    anew: bool,
    change: impl FnOnce(&str) -> Result<String, Refusal>,
) -> Result<(), Refusal> {
    let _one = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    check_closed()?;
    let path = bindings(ctx);
    let bytes = read_file(&path)?;
    let old = bytes.as_deref().map_or_else(fresh, decode_text);
    let is_sound = bytes.as_deref().is_none_or(is_plain) && file::read(&old).problems.is_empty();
    if !anew && !is_sound {
        return Err(Stop::from(text!("controls.repairFirst")).into());
    }
    let new = change(&old)?;
    if bytes.as_deref() == Some(new.as_bytes()) {
        return Ok(());
    }
    if anew && let Some(bytes) = &bytes {
        keep_copy(&path, bytes)?;
    }
    Ok(written(&path, &new)?)
}

/// Which keys the window wants. Only controls and keys there are.
fn named(changes: BTreeMap<String, Vec<String>>) -> Result<file::Keys, Refusal> {
    let one = |(name, names): (String, Vec<String>)| {
        let mut list = vec![];
        for id in &names {
            let binding = keys::key(id)
                .map(Binding::plain)
                .or_else(|| Binding::tag(id).filter(|k| k.id() == *id))?;
            if !list.contains(&binding) {
                list.push(binding);
            }
        }
        Some((schema().control(&name)?, list))
    };
    let named: Option<file::Keys> = changes.into_iter().map(one).collect();
    named
        .filter(|keys| !keys.is_empty())
        .ok_or(Refusal::Unknown)
}

/// Whether every new key is one the game acts on, and there are not too many. What the file has already may stay.
fn fit(changes: &file::Keys, old: &file::Keys) -> bool {
    changes.iter().all(|(name, list)| {
        let own = &old[name];
        // Other exact positions may only be echoed from this action's current file.
        let fits = |k: &Binding| {
            own.contains(k)
                || (keys::fits(name, k.vk)
                    && (k.scan == 0 || matches!((k.vk, k.scan), (b'M', 0x27 | 0x32))))
        };
        list.iter().all(fits) && list.len() <= MOST_KEYS.max(own.len())
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MouseChange {
    enabled: Option<bool>,
    sensitivity: Option<f32>,
    invert_y: Option<bool>,
    auto_center: Option<Center>,
    menu_mouse: Option<bool>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Center {
    Auto,
    On,
    Off,
}

impl MouseChange {
    fn lines(&self) -> Result<Vec<(&'static str, String)>, Refusal> {
        let on_off = |on: bool| if on { "on" } else { "off" }.to_owned();
        let mut lines = vec![];
        for (name, value) in [
            ("Enabled", self.enabled),
            ("InvertY", self.invert_y),
            ("MenuMouse", self.menu_mouse),
        ] {
            lines.extend(value.map(|on| (name, on_off(on))));
        }
        if let Some(sensitivity) = self.sensitivity {
            if !file::SENSITIVITY.contains(&sensitivity) {
                return Err(Refusal::Unknown);
            }
            lines.push(("MouseSensitivity", format!("{sensitivity:.5}")));
        }
        if let Some(center) = self.auto_center {
            let value = match center {
                Center::Auto => "auto",
                Center::On => "on",
                Center::Off => "off",
            };
            lines.push(("VehicleAutoCenter", value.to_owned()));
        }
        Ok(lines)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PadChange {
    layout: Option<String>,
    vibration: Option<u32>,
    dead_zone: Option<u32>,
    /// The button the game gets, and the one on the controller for it.
    swap: Option<(String, String)>,
    /// Everything as it was at first.
    #[serde(default)]
    reset: bool,
}

impl PadChange {
    fn apply(&self, pad: &mut Pad) -> Option<()> {
        if self.reset {
            *pad = Pad::default();
        }
        if let Some(layout) = &self.layout {
            pad.layout = pad::LAYOUTS.into_iter().find(|own| own == layout)?;
        }
        if let Some(percent) = self.vibration {
            pad.vibration = Some(percent).filter(|n| *n <= pad::STRONGEST)?;
        }
        if let Some(percent) = self.dead_zone {
            pad.dead_zone = Some(percent).filter(|n| *n <= pad::WIDEST)?;
        }
        if let Some((target, source)) = &self.swap {
            pad.swap(target, source)?;
        }
        Some(())
    }
}

fn change_pad(ctx: &Ctx, change: &PadChange) -> Result<(), Refusal> {
    // Before the file is read, so that a wrong one never touches it.
    change.apply(&mut Pad::default()).ok_or(Refusal::Unknown)?;
    let _one = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    check_closed()?;
    let path = pad_file(ctx).ok_or(Refusal::Unknown)?;
    let bytes = read_file(&path)?.unwrap_or_default();
    let mut pad = Pad::read(pad_text(&bytes));
    change.apply(&mut pad).ok_or(Refusal::Unknown)?;
    let is_text = std::str::from_utf8(&bytes).is_ok();
    if !bytes.is_empty() && (change.reset || !is_text || pad::has_more(pad_text(&bytes))) {
        keep_copy(&path, &bytes)?;
    }
    Ok(written(&path, &pad.write())?)
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        // The window came back: the player may have changed something in the game or in an editor.
        "look" => {}
        "keys" => {
            let changes = named(input(value)?)?;
            edit(ctx, false, |old| {
                let is_right = fit(&changes, &file::read(old).keys);
                is_right
                    .then(|| file::with_changes(old, &changes))
                    .ok_or(Refusal::Unknown)
            })?;
        }
        "mouse" => {
            let lines = input::<MouseChange>(value)?.lines()?;
            edit(ctx, false, |old| {
                Ok(lines.iter().fold(old.to_owned(), |text, (name, value)| {
                    file::with(&text, name, Some(value))
                }))
            })?;
        }
        "repair" => edit(ctx, true, |old| Ok(file::repaired(old)))?,
        "reset" => {
            // Its settings of the mouse and the player's comments stay.
            let all = schema()
                .defaults
                .iter()
                .map(|(name, keys)| (schema().control(name).expect("one of them"), keys.clone()));
            let all: file::Keys = all.collect();
            edit(ctx, true, |old| {
                Ok(file::with_changes(&file::repaired(old), &all))
            })?;
        }
        "pad" => change_pad(ctx, &input(value)?)?,
        _ => return Err(Refusal::Unknown),
    }
    refresh(ctx);
    reply(())
}
