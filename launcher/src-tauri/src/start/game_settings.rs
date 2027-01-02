//! The game's own settings file: `Set-GameSettings`.
//!
//! The game writes the full file at its first start and its F10 menu changes it. What the launcher wrote is kept beside
//! it in `launcher-wrote.ini`: a value in the file that differs from that, while the launcher's own pick did not change,
//! was picked in F10 and is kept and taken over into the launcher's settings.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::ctx::Ctx;
use crate::files;
use crate::hardware::Hardware;
use crate::ini;
use crate::launch::policy::set_reflections;
use crate::launch::profile::is_low_end;
use crate::pairs::Pairs;
use crate::schema::schema;
use crate::settings::Settings;
use crate::ui::Done;

use super::linked::{self, FLARE, SHARPENING, one_of, plain, same};
use super::sync;

/// Settings of the launcher that `launcher-wrote.ini` notes as they were when it was written.
const PICKS: [&str; 23] = [
    "Console",
    "Profile",
    "UpscaleQuality",
    "FsrVersion",
    "Upscaler",
    "Taa",
    "FrameGen",
    "Resolution",
    "Ultrawide",
    "CameraFov",
    "Window",
    "FrameRate",
    "AntiLag",
    "D_upscaler_sharpening",
    "D_texture_detail",
    "D_reflection_quality",
    "D_full_size_glass",
    "D_full_size_water",
    "D_screen_lighting",
    "D_directional_shadow_quality",
    "D_rt_directional_shadows",
    "D_rt_dynamic_shadows",
    "D_global_illumination_quality",
];
const BLANK: [char; 2] = [' ', '\t'];
const FLARES: &str = "lens_flare_intensity";

/// What decides beside the files.
pub struct Rules<'a> {
    pub hardware: &'a Hardware,
    /// `-TuneStep`: takes nothing over.
    pub tune: bool,
    /// The older engine for RX 6000 cards runs, `Test-OldEngine`.
    pub old_engine: bool,
    /// Without the window `$choices` is empty and only a few picks are taken over.
    pub window: bool,
    /// Settings that F10 changed and `jaxe.ini` does not have yet.
    pub unsaved: &'a [&'static str],
}

/// What the files should have.
#[derive(Debug, PartialEq, Eq)]
pub struct Resolved {
    /// `settings.ini`.
    pub text: String,
    /// The game's settings, with what F10 picked.
    pub game: Pairs,
    /// Keep the original preset as the comparison point for edits that have no launcher row.
    preset: Pairs,
    /// Picks for the launcher's own settings.
    pub taken: Vec<(String, String)>,
}

/// Taken while both files are read or written: the window takes over F10's changes also beside a start.
pub fn hold() -> MutexGuard<'static, ()> {
    static FILES: Mutex<()> = Mutex::new(());
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The text of a file, "" without one, as `[IO.File]::ReadAllText` reads it.
pub fn read(path: &Path) -> io::Result<Option<String>> {
    match files::patiently(|| fs::read(path)) {
        Ok(bytes) => Ok(Some(ini::decode_text(&bytes))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `$choices[$key]`, and the short list that stands in for it without the window.
fn choices(key: &str, window: bool) -> Vec<&'static str> {
    if window {
        return schema().choices(key).iter().map(String::as_str).collect();
    }
    match key {
        "D_lens_flare_intensity" => [&["Profile"], &FLARE[..]].concat(),
        "D_reflection_quality" => vec!["low", "medium", "high", "ultra"],
        "D_screen_lighting" => vec!["off", "low", "medium", "high"],
        "D_texture_detail" => vec!["full", "1 level down", "2 levels down"],
        "D_full_size_glass" | "D_full_size_water" => vec!["off", "on"],
        _ => vec![],
    }
}

/// Works out both files: which values of `wanted` go into `text`, and which ones F10 changed since `wrote`.
pub fn resolve(
    text: &str,
    wrote: &Pairs,
    wanted: &Pairs,
    settings: &Settings,
    rules: &Rules,
) -> Resolved {
    let mut settings = settings.clone();
    let mut text = text.to_owned();
    let mut taken = vec![];
    let mut game: Pairs = wanted.iter().map(|(k, v)| (k, plain(v))).collect();
    let mut write = vec![];
    let mut reflection_changed = false;
    let mut preset = Pairs::default();
    let same_preset = ["Console", "Profile"].iter().all(|key| {
        wrote.get(&format!("pick_{key}")).is_none_or(|old| {
            let value = if *key == "Profile" && old.eq_ignore_ascii_case("Other") {
                "Auto"
            } else {
                old
            };
            settings.is(key, value)
        })
    });
    let pro = settings.is("Console", "PS5 Pro") && !rules.old_engine;
    let keys: Vec<String> = game.iter().map(|(k, _)| k.to_owned()).collect();

    for key in &keys {
        let k = key.as_str();
        let found = find(&text, k).map(str::to_owned);
        let exists = found.is_some();
        let in_file = found.as_deref();
        let some = in_file.filter(|v| !v.is_empty());
        let pick = format!("D_{k}");
        let noted = wrote.get(&format!("pick_{pick}"));
        let own = settings.iter().any(|(name, _)| name == pick);
        let picked = own.then(|| settings.get(&pick).to_owned());
        let was = wrote.get(k);
        let changed = !same(in_file, was);
        let default = same(game.get(k), Some("default"));

        // F10 keeps these for the next start. The launcher has no control for them, so its valid picks stay.
        if let Some(value) = some.filter(|_| !rules.tune && default)
            && (one_of(k, &["bvh_quality", "rt_local_shadows"])
                && one_of(value, &["low", "medium", "high", "ultra"])
                || one_of(k, &["rt_lod_light_shadows"]) && one_of(value, &["on", "off"]))
        {
            game.set(k, value);
        }
        // The defaults of Series X go when PS5 Pro is picked, but not what was picked in F10.
        const NO_CONTROL: [&str; 5] = [
            "bvh_quality",
            "rt_local_shadows",
            "rt_lod_light_shadows",
            "local_shadow_quality",
            "tex_lod_scale_global",
        ];
        if pro
            && same(game.get(k), Some("default"))
            && some.is_some()
            && changed
            && one_of(k, &NO_CONTROL)
        {
            game.remove(k);
            continue;
        }

        let mut take = was.is_some() && changed && same(game.get(k), was);
        if take
            && !rules.tune
            && same_preset
            && let Some(value) = some
            && match k {
                "tex_lod_scale_global" => one_of(
                    value,
                    &["default", "0.25", "0.5", "0.75", "1", "1.5", "2", "4"],
                ),
                "local_shadow_quality" => {
                    one_of(value, &["default", "low", "medium", "high", "ultra"])
                }
                _ => false,
            }
        {
            preset.set(k, game.text(k));
            game.set(k, value);
            continue;
        }
        let layer = one_of(k, &["full_size_glass", "full_size_water"]);
        // Memory management can change what the profile means between two starts.
        let full = |v: Option<&str>| v.is_some_and(|v| one_of(v, &["full", "1 level down"]));
        if k == "texture_detail"
            && same(picked.as_deref(), Some("Profile"))
            && full(was)
            && full(game.get(k))
        {
            take = changed;
        }
        const NOTED: [&str; 7] = [
            "screen_lighting",
            "reflection_quality",
            "texture_detail",
            "directional_shadow_quality",
            "rt_directional_shadows",
            "rt_dynamic_shadows",
            "global_illumination_quality",
        ];
        if (layer || one_of(k, &NOTED))
            && let Some(noted) = noted
            && !same(
                Some(plain(picked.as_deref().unwrap_or(""))),
                Some(plain(noted)),
            )
        {
            take = false;
        }
        if k == "screen_lighting" && take && !rules.tune && same(in_file, Some("default")) {
            settings.set(&pick, "Profile");
            taken.push((pick.clone(), "Profile".to_owned()));
            game.set(k, "off");
            take = false;
        }
        if layer {
            // Reset in F10 means off. The value is written back, as for a reset to the profile.
            if same(in_file, Some("default")) && take && !rules.tune {
                settings.set(&pick, "Profile");
                taken.push((pick.clone(), "Profile".to_owned()));
                game.set(k, "off");
            }
            if !in_file.is_some_and(|v| one_of(v, &["on", "off"])) {
                take = false;
            }
        }
        if k == "upscaler_sharpening"
            && !rules.tune
            && let Some(value) = in_file
        {
            if noted.is_some() {
                take = same(picked.as_deref(), noted) && changed;
            }
            let value = linked::sharpening(value);
            if take && one_of(value, &SHARPENING) && !same(Some(value), was) {
                settings.set(&pick, value);
                taken.push((pick, value.to_owned()));
                game.set(k, value);
            }
            write.push((k, exists));
            continue;
        }
        if k == FLARES {
            // A value set by hand stays at the first start. Going back to the profile here wins over F10.
            let unchanged = match noted {
                Some(noted) => same(picked.as_deref(), Some(noted)),
                None => same(picked.as_deref(), Some("Profile")) || same(game.get(k), was),
            };
            take = unchanged && changed && !same(in_file, Some("Profile"));
        }
        if !rules.tune && take && own {
            let list = choices(&pick, rules.window);
            let choice = in_file.and_then(|value| {
                list.into_iter()
                    .find(|choice| same(Some(plain(choice)), Some(value)))
                    .map(|choice| (choice, value.to_owned()))
            });
            if let Some((choice, value)) = choice {
                settings.set(&pick, choice);
                taken.push((pick, choice.to_owned()));
                game.set(k, value);
                reflection_changed |= k == "reflection_quality";
                continue;
            }
        }
        write.push((k, exists));
    }

    // F10 may have changed the reflections and the global illumination. Both are settled before either is written.
    if reflection_changed && game.contains("full_size_reflections") {
        let low = !pro && is_low_end(rules.hardware, &settings);
        set_reflections(&mut game, &settings, low);
    }
    for (k, exists) in write {
        let line = format!("{k} = {}", game.text(k));
        text = match exists {
            true => replace(&text, k, &line),
            false => format!("{}\r\n{line}\r\n", text.trim_end()),
        };
    }
    Resolved {
        text,
        game,
        preset,
        taken,
    }
}

/// What a line has after `key =`.
fn after<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let line = line.trim_start_matches(BLANK).strip_prefix(key)?;
    line.trim_start_matches(BLANK).strip_prefix('=')
}

/// The first value of a key in the game's file.
fn find<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let values = text.split('\n').filter_map(|line| after(line, key));
    values
        .map(|value| value.strip_suffix('\r').unwrap_or(value))
        .find(|value| !value.contains('\r'))
        .map(|value| value.trim_matches(BLANK))
}

/// Every line of a key becomes `new`. The others and all line ends stay.
fn replace(text: &str, key: &str, new: &str) -> String {
    let lines = text.split_inclusive('\n');
    let lines = lines.map(|line| match after(line, key) {
        Some(value) => {
            let end = value.find(['\r', '\n']).map_or("", |at| &value[at..]);
            format!("{new}{end}")
        }
        None => line.to_owned(),
    });
    lines.collect()
}

/// `launcher-wrote.ini` after a write. For the settings in `unsaved` it stays as it was `before`, so that the next look
/// at the game's file finds F10's changes again.
fn note(game: &Pairs, settings: &Settings, before: &Pairs, unsaved: &[&str]) -> String {
    let mut lines = vec![];
    let pick = |key: &str| format!("pick_{key}={}", settings.get(key));
    if game.contains(FLARES) {
        lines.push(pick("D_lens_flare_intensity"));
    } else {
        // An engine without this setting leaves alone what is noted for the others.
        for key in [FLARES, "pick_D_lens_flare_intensity"] {
            lines.extend(before.get(key).map(|value| format!("{key}={value}")));
        }
    }
    lines.extend(game.iter().map(|(k, v)| format!("{k}={v}")));
    lines.extend(PICKS.map(pick));
    for name in unsaved.iter().flat_map(|key| sync::noted_as(key)) {
        lines.retain(|line| line.split_once('=').is_none_or(|(n, _)| n != name));
        lines.extend(before.get(&name).map(|value| format!("{name}={value}")));
    }
    joined(&lines)
}

fn joined(lines: &[String]) -> String {
    lines.iter().map(|line| format!("{line}\r\n")).collect()
}

/// Where the settings of a title are.
pub struct Files {
    dir: PathBuf,
}

impl Files {
    pub fn new(root: &Path, title_id: &str) -> Self {
        Self {
            dir: root.join(title_id),
        }
    }

    pub fn settings(&self) -> PathBuf {
        self.dir.join("settings.ini")
    }

    pub fn wrote(&self) -> PathBuf {
        self.dir.join("launcher-wrote.ini")
    }

    fn resolve(&self, wanted: &Pairs, settings: &Settings, rules: &Rules) -> io::Result<Work> {
        let text = read(&self.settings())?;
        let wrote = linked::read_wrote(&read(&self.wrote())?.unwrap_or_default());
        let text = text.unwrap_or_else(|| "[untested]\r\n".to_owned());
        let resolved = resolve(&text, &wrote, wanted, settings, rules);
        Ok(Work { wrote, resolved })
    }

    /// `-PreviewOnly`: what `write` would do, without doing it.
    pub fn preview(&self, wanted: &Pairs, settings: &Settings, rules: &Rules) -> io::Result<Pairs> {
        Ok(self.resolve(wanted, settings, rules)?.resolved.game)
    }

    /// Writes the game's settings, and what F10 changed into `settings`. `save` keeps that in `jaxe.ini`, which a
    /// benchmark does not. The start goes on when that fails.
    pub fn write(
        &self,
        ctx: &Ctx,
        game: &mut Pairs,
        settings: &mut Settings,
        rules: &Rules,
        save: bool,
    ) -> Done {
        let _files = hold();
        let Work { wrote, resolved } = self.resolve(game, settings, rules)?;
        for (key, value) in &resolved.taken {
            settings.set(key, value);
        }
        let mut unsaved: Vec<&str> = rules.unsaved.to_vec();
        if save && super::save(ctx, &resolved.taken).is_err() {
            unsaved.extend(resolved.taken.iter().map(|(key, _)| key.as_str()));
        }
        *game = resolved.game;
        write(&self.settings(), &resolved.text)?;
        let mut stamp = game.clone();
        for (key, value) in resolved.preset.iter() {
            stamp.set(key, value);
        }
        write(&self.wrote(), &note(&stamp, settings, &wrote, &unsaved))?;
        Ok(())
    }

    /// `-Recovery`: a file of its own for one start, new each time. The engine writes F10's changes there too.
    pub fn write_recovery(&self, game: &Pairs) -> Done {
        let values = game.iter().map(|(k, v)| format!("{k} = {}", plain(v)));
        let lines: Vec<_> = ["[untested]".to_owned()]
            .into_iter()
            .chain(values)
            .collect();
        write(&self.dir.join("settings-recovery.ini"), &joined(&lines))?;
        Ok(())
    }
}

struct Work {
    wrote: Pairs,
    resolved: Resolved,
}

pub fn plain_values(game: &Pairs) -> Pairs {
    game.iter().map(|(k, v)| (k, plain(v))).collect()
}

/// A whole file at once. A lock by another program is waited for, a link stays one.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    files::write_whole(&path, text.as_bytes())
}
