//! The key that opens VISE's menu. VISE stores it beside its menu, independently of the downloaded bundle: under
//! `ui.toggle_vk`, in older profiles as `toggle_vk` at the root.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::base::Base;
use super::place::read_word;
use super::vise;
use crate::files::{is_link, write_new, write_whole};
use crate::pairs::Pairs;
use crate::settings::Settings;

const INSERT: i64 = 45;
/// The whole file as the previous launcher wrote it. Only this one is moved from F5 to Insert: a richer profile can
/// have F5 on purpose and stays byte for byte as it is.
const OLD_DEFAULT: &str = r#"{"ui":{"toggle_vk":116}}"#;
const LARGEST: usize = 512 << 10;

fn path(base: &Base) -> PathBuf {
    base.bin().join("plugins").join("vise-menu-settings.json")
}

struct Profile {
    text: String,
    nested: bool,
    toggle: Option<Value>,
}

impl Profile {
    fn is_old_default(&self) -> bool {
        self.text == OLD_DEFAULT
    }

    /// The key, when it is one.
    fn key(&self) -> Option<i64> {
        let key = self.toggle.as_ref()?.as_i64()?;
        (1..=254).contains(&key).then_some(key)
    }
}

fn unsupported() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// `Read-ViseMenuProfile`: `None` when there is none yet.
fn read(base: &Base) -> io::Result<Option<Profile>> {
    let path = path(base);
    let bytes = match fs::metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if m.len() > LARGEST as u64 || is_link(&path) => return Err(unsupported()),
        Ok(_) => fs::read(&path)?,
    };
    let text = String::from_utf8(bytes).map_err(|_| unsupported())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
    let Ok(Value::Object(all)) = serde_json::from_str(&text) else {
        return Err(unsupported());
    };
    let nested = named(&all, "ui");
    let ui = match nested {
        None => &all,
        Some(Value::Object(ui)) => ui,
        Some(_) => return Err(unsupported()),
    };
    let toggle = named(ui, "toggle_vk").cloned();
    let nested = nested.is_some();
    Ok(Some(Profile {
        text,
        nested,
        toggle,
    }))
}

/// PowerShell finds a property whatever its case.
fn named<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    let found = map.iter().find(|(key, _)| key.eq_ignore_ascii_case(name));
    found.map(|(_, value)| value)
}

/// `Get-ViseMenuKey`: the key as the window names it. Before a start this already says what the start will change.
pub fn shown(base: &Base) -> String {
    match read(base) {
        Ok(Some(menu)) if !menu.is_old_default() => {}
        _ => return "Insert".to_owned(),
    }
    match name(base) {
        Some(Key::Works(name)) => name,
        _ => "Insert".to_owned(),
    }
}

/// `Get-ViseMenuKey -ForLog`: what survived the start's own change.
pub fn logged(base: &Base) -> String {
    match name(base) {
        Some(Key::Works(name)) => name,
        Some(Key::Reset(saved)) => format!("Insert (saved {saved})"),
        None => "unknown".to_owned(),
    }
}

enum Key {
    Works(String),
    /// The installed VISE sets this one back to Insert.
    Reset(String),
}

fn name(base: &Base) -> Option<Key> {
    let saved = match read(base).ok()??.key()? {
        INSERT => "Insert".to_owned(),
        115 => "F4".to_owned(),
        116 => "F5".to_owned(),
        119 => "F8".to_owned(),
        120 => "F9".to_owned(),
        36 => "Home".to_owned(),
        other => {
            let saved = match other {
                117 => "F6".to_owned(),
                _ => format!("VK {other}"),
            };
            // VISE's sanitize_menu_settings resets all other keys to Insert in these releases. Newer ones are shown
            // with the saved key.
            let tag = read_word(&vise::dir(base).join("version.txt"));
            let resets = ["v0.9.0", "v0.9.1"].contains(&tag.to_ascii_lowercase().as_str());
            return Some(match resets {
                true => Key::Reset(saved),
                false => Key::Works(saved),
            });
        }
    };
    Some(Key::Works(saved))
}

/// `Initialize-ViseMenuKey`: Insert opens the menu unless the player picked a key.
pub fn initialize(base: &Base) {
    // A locked or malformed profile must never keep the game from starting.
    if set_missing_key(base).is_err() {
        base.note("; menu key left unchanged (check vise-menu-settings.json)");
    }
}

fn set_missing_key(base: &Base) -> io::Result<()> {
    let path = path(base);
    let new = format!(r#"{{"ui":{{"toggle_vk":{INSERT}}}}}"#);
    let Some(menu) = read(base)? else {
        return write_new(&path, new.as_bytes());
    };
    let new = if menu.is_old_default() {
        new
    } else if menu.toggle.is_some() {
        return Ok(());
    } else {
        with_key(&menu)?
    };
    // Unless VISE or an editor wrote it meanwhile.
    if read(base)?.is_some_and(|now| now.text == menu.text) {
        write_whole(&path, new.as_bytes())?;
    }
    Ok(())
}

/// The profile with just the missing property added. Writing the whole profile anew could change bookmarks, large
/// numbers and the settings of plugins.
fn with_key(menu: &Profile) -> io::Result<String> {
    static NESTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""ui"\s*:\s*\{"#).expect("a fixed pattern"));
    let at = match menu.nested {
        true => NESTED.find(&menu.text).map(|found| found.end()),
        false => menu.text.find('{').map(|at| at + 1),
    };
    let (before, after) = menu.text.split_at(at.ok_or_else(unsupported)?);
    let comma = if after.trim_start().starts_with('}') {
        ""
    } else {
        ","
    };
    let new = format!(r#"{before}"toggle_vk":{INSERT}{comma}{after}"#);
    let all: Value = serde_json::from_str(&new)?;
    let ui = if menu.nested { &all["ui"] } else { &all };
    match ui["toggle_vk"] == INSERT && new.len() <= LARGEST {
        true => Ok(new),
        false => Err(unsupported()),
    }
}

/// `Set-StoryQuicksave`: lets `mods\quicksave.dll` work in this start only. A switch of the player's own can turn it
/// off, never on in multiplayer, in a benchmark or while Tune drives the game.
pub fn set_story_quicksave(
    base: &Base,
    env: &mut Pairs,
    settings: &Settings,
    bench: bool,
    vise_on: bool,
) {
    const SWITCH: &str = "JAXE_QUICKSAVE";
    let own = env.remove(SWITCH);
    if bench
        || own.is_some_and(|value| value != "1")
        || !settings.on("Mods")
        || settings.on("Multiplayer")
        || !env.text("JAXE_INPUT_SCRIPT").is_empty()
        || env.text("JAXE_DRIVE_BENCH") == "1"
        || env.text("JAXE_NO_MODS") == "1"
        || !base.mods().join("quicksave.dll").is_file()
    {
        return;
    }
    // Quicksave has F5 and F6. The key as it was read back: a locked profile may still have F5.
    let key = || read(base).ok()??.key();
    if vise_on && key().is_none_or(|key| matches!(key, 116 | 117)) {
        return;
    }
    env.set(SWITCH, "1");
}
