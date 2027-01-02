//! What was changed in the game's own F10 menu, taken over into the launcher's settings: `Sync-FromGame`.
//!
//! The launcher writes the shared settings into the game's file at Play and keeps what it wrote beside it. A value in
//! the file other than that, while the launcher's own pick is still the same, was changed in F10. A pick changed in the
//! launcher since then is written over F10's at the next Play.

use std::io;
use std::path::Path;

use crate::ctx::Ctx;
use crate::launch;
use crate::pairs::Pairs;
use crate::schema::schema;
use crate::settings::Settings;
use crate::{saves, title};

use super::game_settings::{self, Files};
use super::linked::{self, Map, one_of, plain, same};

struct Link {
    key: &'static str,
    pick: &'static str,
    map: Values,
}

enum Values {
    Map(Map),
    /// Both write the same.
    Same(&'static [&'static str]),
}

impl Values {
    /// The launcher's value for one of the game's.
    fn launcher(&self, value: &str) -> Option<&'static str> {
        let mut found = match self {
            Self::Map(map) => map.iter().filter(|(_, v)| same(Some(v), Some(value))),
            Self::Same(list) => {
                return list.iter().find(|v| same(Some(v), Some(value))).copied();
            }
        };
        found.next().map(|(k, _)| *k)
    }
}

const fn link(key: &'static str, pick: &'static str, map: Map) -> Link {
    let map = Values::Map(map);
    Link { key, pick, map }
}

const fn alike(key: &'static str, pick: &'static str, list: &'static [&'static str]) -> Link {
    let map = Values::Same(list);
    Link { key, pick, map }
}

/// `$links`.
const LINKS: [Link; 19] = [
    link(
        "directional_shadow_quality",
        "D_directional_shadow_quality",
        linked::SHADOW,
    ),
    link(
        "rt_directional_shadows",
        "D_rt_directional_shadows",
        linked::SHADOW,
    ),
    link("rt_dynamic_shadows", "D_rt_dynamic_shadows", linked::LAYER),
    link(
        "global_illumination_quality",
        "D_global_illumination_quality",
        linked::SHADOW,
    ),
    link(
        "reflection_quality",
        "D_reflection_quality",
        linked::REFLECTION,
    ),
    link("full_size_glass", "D_full_size_glass", linked::LAYER),
    link("full_size_water", "D_full_size_water", linked::LAYER),
    link(
        "screen_lighting",
        "D_screen_lighting",
        linked::SCREEN_LIGHTING,
    ),
    alike(
        "upscaler_sharpening",
        "D_upscaler_sharpening",
        &linked::SHARPENING,
    ),
    alike(
        "lens_flare_intensity",
        "D_lens_flare_intensity",
        &linked::FLARE,
    ),
    link("upscaler_mode", "UpscaleQuality", linked::QUALITY),
    link("fsr_version", "FsrVersion", linked::FSR),
    link("frame_gen", "FrameGen", linked::FRAME_GEN),
    link("fov_scale", "CameraFov", linked::FOV),
    link("resolution", "Resolution", linked::RESOLUTION),
    link("ultrawide", "Ultrawide", linked::ULTRAWIDE),
    link("display_mode", "Window", linked::DISPLAY),
    link("frame_rate", "FrameRate", linked::RATE),
    link("anti_lag", "AntiLag", linked::ANTI_LAG),
];

/// Set together with `FsrVersion`: the line for FSR also says whose upscaler runs.
const UPSCALER: &str = "Upscaler";

/// Whether F10 can change this setting of the launcher: whatever `compare` takes over.
pub fn is_picked(key: &str) -> bool {
    matches!(key, UPSCALER | "Taa") || LINKS.iter().any(|link| link.pick == key)
}

/// The launcher shows a star in front of the best choice of these.
const SHADOWS: [&str; 4] = [
    "directional_shadow_quality",
    "rt_directional_shadows",
    "rt_dynamic_shadows",
    "global_illumination_quality",
];

/// What to take over.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// Settings of the launcher.
    pub picks: Vec<(&'static str, &'static str)>,
    /// Lines of `launcher-wrote.ini`, so that another change in F10 before the next start is seen as well.
    pub noted: Pairs,
}

/// The shared settings in the game's file; the last line of a key counts.
fn read_shared(text: &str) -> Pairs {
    let blank = [' ', '\t'];
    linked::lines(text)
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim_matches(blank), value.trim_matches(blank)))
        .filter(|(key, _)| LINKS.iter().any(|link| link.key.eq_ignore_ascii_case(key)))
        .collect()
}

/// `Sync-FromGameNow`, without the files. `now`: the game's settings of a launch as it is planned now, which only older
/// files need.
pub fn compare(
    in_file: &str,
    wrote: &str,
    settings: &Settings,
    now: impl FnOnce() -> Pairs,
) -> Taken {
    let (in_file, wrote) = (read_shared(in_file), linked::read_wrote(wrote));
    let now = std::cell::LazyCell::new(now);
    let pick = |key: &str| Some(settings.get(key));
    let noted = |key: &str| wrote.get(&format!("pick_{key}"));
    let mut taken = Taken::default();
    // One row of the launcher has both. A new pick there wins over an older change of either in F10.
    let display_edited = ["Resolution", "Ultrawide"]
        .iter()
        .any(|key| noted(key).is_some_and(|was| !same(pick(key), Some(was))));

    for Link {
        key,
        pick: own,
        map,
    } in &LINKS
    {
        if display_edited && one_of(key, &["resolution", "ultrawide"]) {
            continue;
        }
        let (Some(raw), Some(was)) = (in_file.get(key), wrote.get(key)) else {
            continue;
        };
        // The pick is compared as it was when that is known: the size a profile stands for can differ from run to run.
        let unchanged = match noted(own) {
            Some(before) if SHADOWS.contains(key) => {
                same(Some(plain(settings.get(own))), Some(plain(before)))
            }
            Some(before) => same(pick(own), Some(before)),
            // Earlier versions wrote the profile's old value here and did not note the pick.
            None if *key == "lens_flare_intensity" && settings.is(own, "Profile") => true,
            None => same(Some(now.text(key)), Some(was)),
        };
        if !unchanged || same(Some(raw), Some(was)) {
            continue;
        }
        let value = match *key {
            "upscaler_sharpening" => linked::sharpening(raw),
            _ => raw,
        };
        if same(Some(value), Some(was)) {
            continue;
        }
        let default = same(Some(value), Some("default"));
        // The line for FSR also picks the upscaler: off is the game's own.
        if *key == "fsr_version" {
            // A newer manual choice can leave FsrVersion itself unchanged.
            let edited = |key| noted(key).is_some_and(|was| !same(pick(key), Some(was)));
            let native = one_of(settings.get("Taa"), &["Native TAA (no upscaler)", "Off"]);
            if edited(UPSCALER) || native && edited("Taa") {
                continue;
            }
            let first = taken.picks.len();
            if same(Some(value), Some("off")) {
                taken.picks.push((UPSCALER, "Game"));
            } else if default {
                taken.picks.push(("FsrVersion", "Auto"));
            } else if let Some(version) = map.launcher(value) {
                taken
                    .picks
                    .extend([(UPSCALER, "FSR"), ("FsrVersion", version)]);
                if native {
                    taken.picks.push(("Taa", "Default"));
                }
            }
            for (name, choice) in &taken.picks[first..] {
                taken.noted.set(key, raw);
                taken.noted.set(&format!("pick_{name}"), *choice);
            }
            continue;
        }
        let chosen = match *key {
            "resolution" if default => Some("Game"),
            _ => map.launcher(value),
        };
        let Some(chosen) = chosen else { continue };
        if SHADOWS.contains(key) || matches!(*key, "upscaler_sharpening" | "screen_lighting") {
            taken.noted.set(key, raw);
            taken.noted.set(&format!("pick_{own}"), chosen);
        }
        taken.picks.push((own, chosen));
    }
    taken
}

/// The choice as its row has it, with the star.
fn choice(key: &str, value: &'static str) -> &'static str {
    let all = schema().choices(key).iter();
    let mut same = all.filter(|c| c.as_str() == value || plain(c) == value);
    same.next().map_or(value, String::as_str)
}

/// `Sync-FromGame`: takes over what was changed in the game's own menu.
pub fn sync_from_game(ctx: &Ctx) {
    // Never in the way: a file the game is writing, or anything unexpected, leaves the settings as they are. The next
    // time tries again.
    let _ = sync(ctx);
}

/// The lines of `launcher-wrote.ini` about a setting of the launcher: what the game got for it, and the pick then.
pub fn noted_as(own: &str) -> [String; 2] {
    let linked = LINKS.iter().find(|link| link.pick == own);
    let key = match (own, linked) {
        (UPSCALER | "Taa", _) => "fsr_version",
        (_, Some(link)) => link.key,
        (_, None) => own.strip_prefix("D_").unwrap_or(own),
    };
    [key.to_owned(), format!("pick_{own}")]
}

/// Saves what F10 changed. Returns it when `jaxe.ini` could not take it: a start has to use it all the same.
pub fn sync(ctx: &Ctx) -> io::Result<Vec<(&'static str, &'static str)>> {
    let _files = game_settings::hold();
    // There is nothing to compare with when the player's own are not known.
    let Some(settings) = ctx.store.known() else {
        return Ok(vec![]);
    };
    // Without its save profile the folder is not one to read or write.
    if saves::set_identity(ctx, &saves::active_identity(ctx), false).is_err() {
        return Ok(vec![]);
    }
    let Some((_, title)) = title::current(&ctx.install, &settings).filter(|t| !t.1.id.is_empty())
    else {
        return Ok(vec![]);
    };
    let files = Files::new(&saves::data_root(ctx), &title.id);
    let (in_file, wrote) = (files.settings(), files.wrote());
    if !in_file.is_file() || !wrote.is_file() {
        return Ok(vec![]);
    }
    let read = |path: &Path| game_settings::read(path).map(Option::unwrap_or_default);
    let before = read(&wrote)?;
    let taken = compare(&read(&in_file)?, &before, &settings, || {
        launch::preview(ctx).game
    });
    if taken.picks.is_empty() {
        return Ok(vec![]);
    }
    let picks: Vec<_> = taken
        .picks
        .iter()
        .map(|(k, v)| (*k, choice(k, v)))
        .collect();
    if super::save(ctx, &picks).is_err() {
        // Without a note the next look finds them again.
        return Ok(picks);
    }
    if !taken.noted.is_empty() {
        game_settings::write(&wrote, &with_notes(&before, &taken.noted))?;
    }
    Ok(vec![])
}

/// The file with these lines in place of older ones of the same names.
pub(super) fn with_notes(before: &str, noted: &Pairs) -> String {
    let name = |line: &str| {
        line.split_once('=')
            .map_or(line, |(name, _)| name)
            .to_owned()
    };
    let kept = linked::lines(before)
        .filter(|line| !noted.contains(&name(line)))
        .map(str::to_owned);
    let new = noted.iter().map(|(k, v)| format!("{k}={v}"));
    kept.chain(new).map(|line| line + "\r\n").collect()
}
