//! uw-options.ini: created once where jaxe is told (`JAXE_ULTRAWIDE_OPTIONS`, else beside jaxe.exe), never
//! overwritten. Empty or missing entries mean "off". From VI-Ultrawide (MIT, PicaroDL): its options file, read the
//! same way; jaxe's own display mode stands in for its borderless options, and the hosts it checked for (LarpCity,
//! larp) are not jaxe.
use std::path::Path;

pub const INI_NAME: &str = "uw-options.ini";
pub const SAFEZONE_VANILLA_MIN: f64 = 0.93;
const HEADER: &str = "// Ultrawide options for jaxe (from VI-Ultrawide, MIT, PicaroDL). Edit, save, then start the game again.
// Anything left empty (or missing) is ignored: its effect is simply not applied.
// This file is created once; updates only add options that are missing, they never change your values.
";

/// (first key, text): one block per option, so an older file can be topped up with the ones it lacks.
const BLOCKS: [(&str, &str); 8] = [
    ("auto_res", "
// Automatic resolution: true = while res_x and res_y below are empty, use the monitor's own resolution (the HUD
// and menus scale to it). false or empty = off (the game keeps its own resolution).
auto_res = true
"),
    ("res_x", "
// Output resolution in pixels (640-7680 x 360-4320). Set both, or leave both empty (auto_res above decides then).
res_x =
res_y =
"),
    ("fov_scale", "
// Field of view multiplier: 1.2 = 20% wider, 0.8 = 20% narrower (0.5 - 2). Empty = unchanged.
fov_scale =
"),
    ("hud_scale", "
// HUD and menu size. Empty or 1 = 4K proportions (the UI laid out as if the screen were 2160 tall, which is what
// it is designed for), 0.8 = 20% smaller, 2 = twice as large (0.8 - 2). Needs a resolution (auto_res or res_x/res_y).
hud_scale =
"),
    ("safezone_min_x", "
// Safe zone slider minimums (0.1 - 0.93). Lowers the in-game Settings -> Display -> Safe Zone floor from 0.93
// independently per axis (e.g. safezone_min_x = 0.5 allows centering the HUD to 16:9 on 32:9, 0.25 on 64:9).
// Leave empty to keep the game's 0.93 floor on that axis.
safezone_min_x =
safezone_min_y =
"),
    ("loading_art", "
// Loading screen artwork on screens that are not 16:9. fit = the whole picture with black bars at the sides,
// fill = the game's own way (zoomed to fill the screen, top and bottom cut off). Empty = fit.
loading_art = fit
"),
    ("disable_upscaling", "
// Turn off upscaling so the game renders at full native resolution (sharper, heavier on the GPU):
// full = disable all game and VIctory upscaling (FSR, DLSS, etc.; leaves external mods alone),
// game = disable only the game's own built-in upscaling, off or empty = unchanged.
disable_upscaling = off
"),
    ("ignore_gamever", "
// Patch any game version: true = also patch a game version this mod was not made for (it still checks every byte it
// changes and patches nothing if they differ). false or empty = only supported versions are patched.
ignore_gamever = false
"),
];

fn has_key(text: &str, key: &str) -> bool {
    text.lines().any(|l| l.split(['/', ';', '#']).next().and_then(|l| l.split_once('=')).is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
}

/// The blocks of `BLOCKS` that `existing` has no line for (all of them, with the header, for a new file).
fn missing(existing: Option<&str>) -> String {
    match existing {
        None => HEADER.to_string() + &BLOCKS.iter().map(|b| b.1).collect::<String>(),
        Some(t) => BLOCKS.iter().filter(|b| !has_key(t, b.0)).map(|b| b.1).collect(),
    }
}

/// `existing` with every missing block put where it belongs: above the comment of the next option it already has
/// (in `BLOCKS` order), or at the end.
fn top_up(existing: &str) -> String {
    let mut lines: Vec<String> = existing.lines().map(String::from).collect();
    for (i, (key, block)) in BLOCKS.iter().enumerate().rev() {
        let text = lines.join("\n");
        if has_key(&text, key) { continue; }
        let at = BLOCKS[i + 1..].iter().find_map(|(next, _)| {
            let mut at = lines.iter().position(|l| has_key(l, next))?;
            while at > 0 && lines[at - 1].trim_start().starts_with("//") { at -= 1; }
            Some(at)
        });
        let new: Vec<String> = block.trim_start_matches('\n').lines().map(String::from).collect();
        match at {
            Some(at) => { lines.splice(at..at, new.into_iter().chain([String::new()])); }
            None => { lines.push(String::new()); lines.extend(new); }
        }
    }
    lines.join("\n") + "\n"
}

/// Replace `disable_fsr` (and its preceding `//` description) with `disable_upscaling` and its description, keeping
/// whatever value/comment the user had after `=`.
fn migrate_disable_fsr(existing: &str) -> Option<String> {
    if !has_key(existing, "disable_fsr") || has_key(existing, "disable_upscaling") {
        return None;
    }
    let mut lines: Vec<String> = existing.lines().map(String::from).collect();
    let idx = lines.iter().position(|l| has_key(l, "disable_fsr"))?;
    let raw_after = lines[idx].split_once('=')?.1;
    let new_line = if raw_after.is_empty() {
        "disable_upscaling =".to_string()
    } else {
        format!("disable_upscaling ={raw_after}")
    };
    let mut start = idx;
    while start > 0 && lines[start - 1].trim_start().starts_with("//") {
        start -= 1;
    }
    let desc: Vec<String> = BLOCKS
        .iter()
        .find(|(k, _)| *k == "disable_upscaling")?
        .1
        .trim_start_matches('\n')
        .lines()
        .filter(|l| l.trim_start().starts_with("//"))
        .map(String::from)
        .collect();
    let mut replacement = desc;
    replacement.push(new_line);
    lines.splice(start..=idx, replacement);
    Some(lines.join("\n") + "\n")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DisableUpscaling {
    #[default]
    Off,
    Game,
    Full,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub res: Option<(u32, u32)>,
    pub auto_res: bool,
    pub fov: Option<f64>,
    pub hud_scale: Option<f64>,
    pub safezone_min_x: Option<f64>,
    pub safezone_min_y: Option<f64>,
    pub disable_upscaling: DisableUpscaling,
    pub ignore_gamever: bool,
    /// Loading screen art zoomed to fill the screen (the game's own way) instead of fitted with bars.
    pub loading_fill: bool,
}

/// `key = value` lines; `//`, `;` and `#` start a comment. Unknown keys are ignored.
fn value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.split("//").next()?.split([';', '#']).next()?;
        let (k, v) = l.split_once('=')?;
        let v = v.trim();
        (k.trim().eq_ignore_ascii_case(key) && !v.is_empty()).then(|| v.to_string())
    })
}

fn number(text: &str, key: &str, lo: f64, hi: f64) -> Option<f64> {
    let raw = value(text, key)?;
    match raw.parse::<f64>() {
        Ok(v) if (lo..=hi).contains(&v) => Some(v),
        _ => {
            eprintln!("ultrawide: {key} = {raw} is not a number from {lo} to {hi}; ignored");
            None
        }
    }
}

/// The options of the file at `path` (written with its defaults first if there is none, topped up with any it
/// lacks), with `res` over its size when given, and the monitor's size when `auto` (whatever its auto_res says).
pub fn options_at(path: &Path, res: Option<(u32, u32)>, auto: bool) -> Options {
    let mut text = std::fs::read_to_string(path).ok();
    if let Some(migrated) = text.as_deref().and_then(migrate_disable_fsr) {
        match std::fs::write(path, &migrated) {
            Ok(()) => tracing::info!(path = %path.display(), "ultrawide: disable_fsr migrated to disable_upscaling"),
            Err(e) => tracing::warn!(path = %path.display(), error = %e, "ultrawide: options file not written"),
        }
        text = Some(migrated);
    }
    if !missing(text.as_deref()).is_empty() {
        let out = match &text {
            None => missing(None),
            Some(t) => top_up(t),
        };
        match std::fs::write(path, &out) {
            Ok(()) => tracing::info!(path = %path.display(), created = text.is_none(), "ultrawide: options file written"),
            Err(e) => tracing::warn!(path = %path.display(), error = %e, "ultrawide: options file not written"),
        }
        text = Some(out);
    }
    let mut o = parse(&text.unwrap_or_default());
    if res.is_some() {
        o.res = res;
    } else if auto {
        (o.res, o.auto_res) = (None, true);
    }
    if o.res.is_none() && o.auto_res {
        o.res = screen_size();
        match o.res {
            Some((w, h)) => println!("ultrawide      auto_res: the monitor's {w}x{h}"),
            None => println!("ultrawide      auto_res: the monitor's size unknown or out of range; the resolution left alone"),
        }
    }
    o
}

/// The primary monitor's size, if it is inside the range res_x/res_y accept.
fn screen_size() -> Option<(u32, u32)> {
    #[cfg_attr(windows, link(name = "user32"))]
    unsafe extern "system" {
        fn GetSystemMetrics(i: i32) -> i32;
    }
    let (w, h) = unsafe { (GetSystemMetrics(0), GetSystemMetrics(1)) }; // SM_CX/CYSCREEN
    ((640..=7680).contains(&w) && (360..=4320).contains(&h)).then_some((w as u32, h as u32))
}

fn parse(text: &str) -> Options {
    let res = match (number(text, "res_x", 640.0, 7680.0), number(text, "res_y", 360.0, 4320.0)) {
        (Some(x), Some(y)) => Some((x as u32, y as u32)),
        (None, None) => None,
        _ => {
            eprintln!("ultrawide: res_x and res_y must both be set; resolution ignored");
            None
        }
    };
    let on = |k: &str| value(text, k).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"));
    let fov = number(text, "fov_scale", 0.5, 2.0).filter(|f| (f - 1.0).abs() > 1e-6);
    // below 0.8 menu panels shrink but their text doesn't (pause labels get cut off)
    let hud_scale = number(text, "hud_scale", 0.8, 2.0);
    let safezone_min_x = number(text, "safezone_min_x", 0.1, SAFEZONE_VANILLA_MIN).filter(|v| (v - SAFEZONE_VANILLA_MIN).abs() > 1e-6);
    let safezone_min_y = number(text, "safezone_min_y", 0.1, SAFEZONE_VANILLA_MIN).filter(|v| (v - SAFEZONE_VANILLA_MIN).abs() > 1e-6);
    let (auto_res, ignore_gamever) = (on("auto_res"), on("ignore_gamever"));
    let disable_upscaling = match value(text, if has_key(text, "disable_upscaling") { "disable_upscaling" } else { "disable_fsr" })
        .map(|v| v.to_ascii_lowercase())
        .as_deref()
    {
        Some("full" | "true" | "1" | "yes" | "on") => DisableUpscaling::Full,
        Some("game") => DisableUpscaling::Game,
        _ => DisableUpscaling::Off,
    };
    let loading_fill = match value(text, "loading_art").map(|v| v.to_ascii_lowercase()) {
        None => false,
        Some(v) if v == "fit" => false,
        Some(v) if v == "fill" => true,
        Some(v) => {
            eprintln!("ultrawide: loading_art = {v} is not fit or fill; fit used");
            false
        }
    };
    Options { res, auto_res, fov, hud_scale, safezone_min_x, safezone_min_y, disable_upscaling, ignore_gamever, loading_fill }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn the_shipped_text_only_turns_on_auto_res() {
        let o = parse(&missing(None));
        assert!(o.auto_res && o.res.is_none() && o.fov.is_none() && o.disable_upscaling == DisableUpscaling::Off);
        assert_eq!(parse("disable_upscaling = full\n").disable_upscaling, DisableUpscaling::Full);
        assert_eq!(parse("disable_upscaling = game\n").disable_upscaling, DisableUpscaling::Game);
        assert_eq!(parse("disable_upscaling = off\n").disable_upscaling, DisableUpscaling::Off);
        assert_eq!(parse("disable_upscaling = true\n").disable_upscaling, DisableUpscaling::Full);
        assert_eq!(parse("disable_fsr = true\n").disable_upscaling, DisableUpscaling::Full);
        assert_eq!(parse("disable_fsr =\n").disable_upscaling, DisableUpscaling::Off);
        assert!(!parse("auto_res =\n").auto_res && !parse("auto_res = false\n").auto_res);
        assert!(!o.ignore_gamever && parse("ignore_gamever = true\n").ignore_gamever);
        assert!(o.safezone_min_x.is_none() && o.safezone_min_y.is_none());
    }

    #[test]
    fn disable_fsr_migrates_to_disable_upscaling_preserving_toggle() {
        for (val, expected) in [
            (" true", "disable_upscaling = true\n"),
            (" false", "disable_upscaling = false\n"),
            ("", "disable_upscaling =\n"),
            (" on // user note", "disable_upscaling = on // user note\n"),
        ] {
            let old = format!("auto_res = true\n\n// Render at full resolution: old desc\n// line 2\ndisable_fsr ={val}\n");
            let migrated = migrate_disable_fsr(&old).unwrap();
            assert!(!has_key(&migrated, "disable_fsr"));
            assert!(has_key(&migrated, "disable_upscaling"));
            assert!(migrated.contains(expected), "{migrated}");
            assert!(migrated.contains("Turn off upscaling so the game renders at full native resolution"), "{migrated}");
            assert!(!migrated.contains("old desc"), "{migrated}");
            assert!(migrate_disable_fsr(&migrated).is_none());
        }
    }

    #[test]
    fn an_old_file_gets_only_the_missing_options() {
        let old = "res_x = 3440\nres_y = 1440\nborderless_fullscreen = true\nfov_scale =\n";
        let add = missing(Some(old));
        assert!(add.contains("hud_scale =") && !add.contains("res_x =") && !add.contains("fov_scale ="));
        assert!(missing(Some(&(old.to_string() + &add))).is_empty());
        assert!(has_key("  RES_X = 1 // c", "res_x") && !has_key("// res_x = 1", "res_x"));
    }

    #[test]
    fn missing_options_go_in_their_place() {
        // a v0.1.1 file: header, res, borderless, patch_mode (since dropped), fov (no auto_res, no hud_scale)
        let old = HEADER.to_string() + BLOCKS[1].1 + BLOCKS[2].1 + "\n// How the game is patched\npatch_mode =\n" + BLOCKS[3].1;
        let new = top_up(&old.replace("res_x =", "res_x = 3440").replace("res_y =", "res_y = 1440"));
        assert!(missing(Some(&new)).is_empty());
        let (a, r, h) = (new.find("auto_res = true").unwrap(), new.find("// Output resolution").unwrap(), new.find("hud_scale =").unwrap());
        let (sx, sy, la) = (new.find("safezone_min_x =").unwrap(), new.find("safezone_min_y =").unwrap(), new.find("loading_art = fit").unwrap());
        assert!(new.find("This file is created once").unwrap() < a && a < r && r < h && h < sx && sx < sy && sy < la, "{new}");
        assert!(new.contains("auto_res = true\n\n// Output resolution") && new.contains("res_x = 3440\nres_y = 1440\n"));
        assert_eq!(top_up(&new), new, "nothing to add twice");
    }

    #[test]
    fn values_are_read_checked_and_unknown_keys_ignored() {
        let o = parse("res_x = 3440 // wide\nres_y=1440\nborderless_fullscreen = true\nfov_scale = 1.2\npatch_mode = EXE\nsmart_scaling = true\n");
        assert_eq!(o.res, Some((3440, 1440)));
        assert_eq!(o.fov, Some(1.2));
        assert!(parse("res_x = 3440\n").res.is_none(), "both or neither");
        assert!(parse("res_x = 10\nres_y = 10\n").res.is_none(), "out of range");
        assert!(parse("fov_scale = 1\n").fov.is_none(), "1 is no change");
        assert!(parse("fov_scale = 9\n").fov.is_none(), "out of range");
        assert_eq!(parse("safezone_min_x = 0.5\n").safezone_min_x, Some(0.5));
        assert!(parse("safezone_min_x = 0.5\n").safezone_min_y.is_none());
        assert_eq!(parse("safezone_min_y = 0.7\n").safezone_min_y, Some(0.7));
        assert!(parse("safezone_min_y = 0.7\n").safezone_min_x.is_none());
        let both = parse("safezone_min_x = 0.25\nsafezone_min_y = 0.8\n");
        assert_eq!((both.safezone_min_x, both.safezone_min_y), (Some(0.25), Some(0.8)));
        assert!(parse("safezone_min_x = 0.93\n").safezone_min_x.is_none(), "0.93 is vanilla");
        assert!(parse("safezone_min_x = 0.05\n").safezone_min_x.is_none(), "below min");
        assert!(parse("safezone_min_y = 1.0\n").safezone_min_y.is_none(), "above max");
    }
}
