//! `bindings.ini` as the engine reads it (`parse` in `gameinput/mnk.rs`), and changes to single lines of it. The
//! player's comments, their order and what this launcher does not change stay as they are.

use std::collections::BTreeMap;

use super::keys::{key, name};
use super::schema;

/// The keys of every control, by the control's name.
pub type Keys = BTreeMap<&'static str, Vec<Binding>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub vk: u8,
    pub scan: u16,
}

impl Binding {
    pub fn plain(vk: u8) -> Self {
        Self { vk, scan: 0 }
    }

    /// The private choice ID for the window. Only the plain name goes before the #.
    pub fn id(&self) -> String {
        let name = name(self.vk);
        if self.scan == 0 {
            name
        } else {
            format!("{name}:{:02X}", self.scan)
        }
    }

    // BoundKey::with_scan keeps a scan only for letters and OEM punctuation. Leave e.g. "1:30" alone.
    pub fn tag(word: &str) -> Option<Self> {
        let (token, scan) = word.split_once(':')?;
        let vk = key(token)?;
        let scan = u16::from_str_radix(scan, 16).ok()?;
        (matches!(vk, b'A'..=b'Z' | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
            && matches!(scan, 1..=0xFE | 0xE001..=0xE0FE))
        .then_some(Self { vk, scan })
    }
}

/// Left out of the file while it has no key: older engines do not know it.
const OPTIONAL: &str = "OnFootHold";

/// How fast the mouse turns the camera.
pub const SENSITIVITY: std::ops::RangeInclusive<f32> = 0.0002..=0.015;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    pub enabled: bool,
    pub sensitivity: f32,
    pub invert_y: bool,
    /// Whether the camera turns back behind a car: `auto`, `on` or `off`.
    pub auto_center: &'static str,
    pub menu_mouse: bool,
}

#[derive(Debug)]
pub struct Read {
    pub keys: Keys,
    pub mouse: Mouse,
    /// The lines the engine does not take, by their numbers. It then takes none of the file.
    pub problems: Vec<(usize, String)>,
    /// Older files do not have it, and the engine moves some keys of theirs.
    has_camera: bool,
}

fn on_off(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn center(value: &str) -> Option<&'static str> {
    match value.to_ascii_lowercase().as_str() {
        "auto" | "delay" | "pc" => Some("auto"),
        _ => on_off(value).map(|on| if on { "on" } else { "off" }),
    }
}

const PROMPTS: [&str; 9] = [
    "auto",
    "keyboard",
    "keys",
    "mnk",
    "pc",
    "xbox",
    "gamepad",
    "controller",
    "off",
];

fn positive(value: &str) -> Option<f32> {
    value
        .parse()
        .ok()
        .filter(|n: &f32| n.is_finite() && *n > 0.0)
}

fn scans(comment: &str) -> impl Iterator<Item = Option<Binding>> {
    comment
        .trim_start()
        .strip_prefix("jaxe-scan ")
        .unwrap_or_default()
        .split_whitespace()
        .map(Binding::tag)
}

fn keys_of(value: &str, comment: &str) -> Option<Vec<Binding>> {
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return Some(vec![]);
    }
    let mut tags = scans(comment);
    value
        .split(',')
        .map(|word| {
            let vk = key(word)?;
            let tag = tags.next().flatten().filter(|k| k.vk == vk);
            Some(tag.unwrap_or(Binding::plain(vk)))
        })
        .collect()
}

/// A line's name and value, without its comment. `None` for a line that is empty without it.
fn entry(line: &str) -> Option<Result<(&str, &str), ()>> {
    let line = line.split('#').next().unwrap_or("").trim();
    if line.is_empty() {
        return None;
    }
    let parts = line.split_once('=').ok_or(());
    Some(parts.map(|(name, value)| (name.trim(), value.trim())))
}

fn read_line(
    name: &str,
    value: &str,
    line: &str,
    has_camera: bool,
    keys: &mut Keys,
    mouse: &mut Mouse,
) -> Option<()> {
    match name.to_ascii_lowercase().as_str() {
        "enabled" => mouse.enabled = on_off(value)?,
        "inverty" => mouse.invert_y = on_off(value)?,
        "menumouse" => mouse.menu_mouse = on_off(value)?,
        "vehicleautocenter" => mouse.auto_center = center(value)?,
        "mousesensitivity" => {
            mouse.sensitivity = positive(value)?.clamp(*SENSITIVITY.start(), *SENSITIVITY.end());
        }
        // Old files can still name this retired action. Like the engine,
        // validate its keys but never bind them to a live control.
        "aircraftfire" => return keys_of(value, "").map(|_| ()),
        "sensitivity" => return positive(value).map(|_| ()),
        "prompts" => {
            return PROMPTS
                .contains(&value.to_ascii_lowercase().as_str())
                .then_some(());
        }
        _ => {
            let own = schema().control(name)?;
            let comment = line.split_once('#').map_or("", |(_, tail)| tail);
            let own_keys = keys.entry(own).or_default();
            let list = keys_of(value, comment)?;
            if has_camera {
                own_keys.extend(list);
            } else {
                // Older files move Ctrl to crouch and R to reload in place. Keep
                // their order alongside the keys already on those actions.
                for binding in list {
                    let (action, key) = match (own, binding.vk) {
                        ("View", b'V') => ("View", Binding::plain(b'M')),
                        ("LS", 0x11) => ("B", binding),
                        ("B", b'R') => ("X", binding),
                        _ => (own, binding),
                    };
                    keys.entry(action).or_default().push(key);
                }
            }
        }
    }
    Some(())
}

pub fn read(text: &str) -> Read {
    // Even an empty Camera line at the end means the file uses the new layout.
    let has_camera = text.lines().any(
        |line| matches!(entry(line), Some(Ok((name, _))) if name.eq_ignore_ascii_case("Camera")),
    );
    let mut keys = Keys::new();
    let mut mouse = Mouse {
        enabled: true,
        sensitivity: 0.0015,
        invert_y: false,
        auto_center: "auto",
        menu_mouse: true,
    };
    let mut problems = vec![];
    for (i, line) in text.lines().enumerate() {
        let Some(entry) = entry(line) else { continue };
        let read = entry.ok().and_then(|(name, value)| {
            read_line(name, value, line, has_camera, &mut keys, &mut mouse)
        });
        if read.is_none() {
            problems.push((i + 1, line.trim().to_owned()));
        }
    }
    fill(&mut keys);
    Read {
        keys,
        mouse,
        problems,
        has_camera,
    }
}

/// The controls that leave a key alone which the player uses for something else.
fn came_later(name: &str) -> bool {
    name.starts_with("Light")
        || name == "FullRT"
        || name.ends_with("Less")
        || name.ends_with("More")
}

/// What the engine gives a file from before a control was there.
fn fill(keys: &mut Keys) {
    keys.entry("Camera")
        .or_insert_with(|| vec![Binding::plain(b'V')]);
    let always = |name: &str| {
        matches!(name, "Handbrake" | "Focus" | "RightStickMouse")
            || name.starts_with("Look")
            || name.starts_with("Aircraft")
    };
    for (name, defaults) in &schema().defaults {
        if always(name) && !keys.contains_key(name.as_str()) {
            keys.insert(name, defaults.clone());
        }
    }
    for (name, defaults) in &schema().defaults {
        let is_taken = |key: &Binding| {
            let others = keys.iter().filter(|(own, _)| !own.starts_with("Aircraft"));
            others
                .flat_map(|(_, keys)| keys)
                .any(|own| own.vk == key.vk)
        };
        if came_later(name) && !keys.contains_key(name.as_str()) && !defaults.iter().any(is_taken) {
            keys.insert(name, defaults.clone());
        }
    }
    // The others have no key without a line.
    for (name, _) in &schema().defaults {
        keys.entry(name).or_default();
    }
}

fn list(keys: &[Binding]) -> String {
    if keys.is_empty() {
        return "none".to_owned();
    }
    let mut text = keys
        .iter()
        .map(|k| name(k.vk))
        .collect::<Vec<_>>()
        .join(", ");
    if keys.iter().any(|k| k.scan != 0) {
        text.push_str(" # jaxe-scan");
        for k in keys {
            text.push(' ');
            if k.scan == 0 {
                text.push('-');
            } else {
                text.push_str(&k.id());
            }
        }
    }
    text
}

/// The lines with the ends they have. A file can have both kinds, and none after its last line.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split_inclusive('\n').map(|line| {
        let own = line.strip_suffix('\n').unwrap_or(line);
        let own = own
            .strip_suffix('\r')
            .filter(|_| own.len() < line.len())
            .unwrap_or(own);
        line.split_at(own.len())
    })
}

/// The end for a new line.
fn end_of(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn push_line(out: &mut String, line: &str, end: &str) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(end);
    }
    out.push_str(line);
    out.push_str(end);
}

/// The engine reads only a leading, case-sensitive "jaxe-scan " after the first #.
/// Each word takes a key's place, even a dash or a player's word. A later tag can still match.
fn player_comment(line: &str, name: &str) -> Option<String> {
    let comment = &line[line.find('#')?..];
    let tags = comment[1..].trim_start().strip_prefix("jaxe-scan");
    let Some(tags) = tags.filter(|s| s.starts_with(' ') && schema().control(name).is_some()) else {
        return Some(comment.to_owned());
    };
    let mut kept = String::new();
    let mut rest = tags;
    let mut found = false;
    for word in tags.split_whitespace() {
        let (space, tail) = rest.split_once(word).unwrap();
        // A saved scan list precedes the original # comment. Never expose a second scan header.
        if found
            && kept.is_empty()
            && let Some(note) = rest.trim_start().strip_prefix('#')
            && scans(note).flatten().next().is_none()
        {
            return Some(format!("#{note}"));
        }
        rest = tail;
        if Binding::tag(word).is_some() {
            found = true;
        } else if word != "-" || !kept.is_empty() {
            // F10 uses dashes for empty slots. Keep dashes in prose and each word's own spacing.
            kept.push_str(space);
            kept.push_str(word);
        }
    }
    if !found {
        return Some(comment.to_owned());
    }
    (!kept.is_empty()).then(|| format!("#{kept}{rest}"))
}

/// Gives `name` one line with this value, in the place of its first one. `None` takes its lines away. The player's
/// comments behind them stay.
pub fn with(text: &str, name: &str, value: Option<&str>) -> String {
    let mut value = value;
    let mut out = String::with_capacity(text.len() + 32);
    for (line, end) in lines(text) {
        let is_own = matches!(entry(line), Some(Ok((own, _))) if own.eq_ignore_ascii_case(name));
        if !is_own {
            out.push_str(line);
            out.push_str(end);
            continue;
        }
        let comment = player_comment(line, name);
        if let Some(value) = value.take() {
            out.push_str(&format!("{name} = {value}"));
            if let Some(comment) = comment {
                out.push(' ');
                out.push_str(&comment);
            }
        } else if let Some(comment) = comment {
            out.push_str(&comment);
        } else {
            continue;
        }
        out.push_str(end);
    }
    if let Some(value) = value {
        push_line(&mut out, &format!("{name} = {value}"), end_of(text));
    }
    out
}

fn with_keys(text: &str, name: &str, keys: &[Binding]) -> String {
    let value = (name != OPTIONAL || !keys.is_empty()).then(|| list(keys));
    with(text, name, value.as_deref())
}

/// The file with other keys for these controls. Every other control keeps the keys it had, also those the engine works
/// out for controls without a line, which can depend on the ones that change.
pub fn with_changes(text: &str, changes: &Keys) -> String {
    let before = read(text);
    let mut wanted = before.keys;
    wanted.extend(changes.iter().map(|(name, keys)| (*name, keys.clone())));
    let mut out = text.to_owned();
    for (name, keys) in &wanted {
        // Make the camera explicit first. The second pass then fixes only keys that actually moved,
        // leaving the other actions' lines (including their scans) alone even in an old file.
        if changes.contains_key(name) || (!before.has_camera && *name == "Camera") {
            out = with_keys(&out, name, keys);
        }
    }
    let after = read(&out).keys;
    for (name, keys) in &wanted {
        if after[name] != *keys {
            out = with_keys(&out, name, keys);
        }
    }
    out
}

/// The file with the lines the engine does not take turned into comments. A control that has no other line gets one with
/// the keys of the wrong line that are right, else with its first keys. So does one without any line, which may be what
/// a wrong name meant: without a line it would have no key in the game.
pub fn repaired(text: &str) -> String {
    let bad: Vec<usize> = read(text)
        .problems
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    let control = |line| match entry(line) {
        Some(Ok((name, value))) => schema().control(name).map(|name| (name, value)),
        _ => None,
    };
    let good = lines(text).enumerate();
    let mut there: Vec<&str> = good
        .filter(|(i, _)| !bad.contains(&(i + 1)))
        .filter_map(|(_, (line, _))| Some(control(line)?.0))
        .collect();
    let mut out = String::with_capacity(text.len() + 64);
    for (i, (line, end)) in lines(text).enumerate() {
        if !bad.contains(&(i + 1)) {
            out.push_str(line);
            out.push_str(end);
            continue;
        }
        out.push_str(&format!("# {line}{end}"));
        let Some((name, value)) = control(line).filter(|(name, _)| !there.contains(name)) else {
            continue;
        };
        there.push(name);
        let mut keys: Vec<_> = value
            .split(',')
            .filter_map(key)
            .map(Binding::plain)
            .collect();
        if keys.is_empty() {
            let first = schema().defaults.iter().find(|(own, _)| own == name);
            keys = first.expect("one of them").1.clone();
        }
        if name != OPTIONAL || !keys.is_empty() {
            push_line(&mut out, &format!("{name} = {}", list(&keys)), end_of(text));
        }
    }
    let after = read(&out).keys;
    for (name, keys) in &schema().defaults {
        let is_lost = !there.contains(&name.as_str()) && after[name.as_str()].is_empty();
        if is_lost && !came_later(name) && !keys.is_empty() {
            push_line(&mut out, &format!("{name} = {}", list(keys)), end_of(text));
        }
    }
    out
}
