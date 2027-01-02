//! What the launcher's settings and the game's own (F10) call the same thing: the `$Linked` tables. The launcher
//! writes them into the game's settings file at Play, and takes over what F10 changed there.

use crate::pairs::Pairs;

use super::Plan;

/// The launcher's value and the one in the game's settings file.
pub type Links = &'static [(&'static str, &'static str)];

pub const QUALITY: Links = &[
    ("Native", "native"),
    ("Ultra Quality", "ultra quality"),
    ("Quality", "quality"),
    ("Balanced", "balanced"),
    ("Performance", "performance"),
    ("Ultra Performance", "ultra performance"),
];
pub const FSR: Links = &[("4.1 (FSR 4)", "4.1"), ("3.1 (FSR 3)", "3.1")];
pub const FRAME_GEN: Links = &[
    ("Off", "off"),
    ("XeSS 2x", "xess 2x"),
    ("FSR 2x", "fsr 3.1 2x"),
];
pub const RESOLUTION: Links = &[
    ("4K", "3840x2160"),
    ("1440p", "2560x1440"),
    ("1080p", "1920x1080"),
    ("936p", "1664x936"),
    ("720p", "1280x720"),
];
pub const ULTRAWIDE: Links = &[
    ("Off", "off"),
    ("Auto (this monitor)", "auto"),
    ("2560x1080 (21:9)", "2560x1080"),
    ("3440x1440 (21:9)", "3440x1440"),
    ("3840x1600 (21:9)", "3840x1600"),
    ("5120x2160 (21:9)", "5120x2160"),
    ("3840x1080 (32:9)", "3840x1080"),
    ("5120x1440 (32:9)", "5120x1440"),
];
/// Fullscreen is borderless in the game too (jaxe has no exclusive fullscreen); the No Signal fix is borderless with
/// its own switches, kept from the launcher's pick.
pub const DISPLAY: Links = &[
    ("Windowed", "windowed"),
    ("Borderless", "borderless"),
    ("Fullscreen", "fullscreen"),
];
pub const RATE: Links = &[
    ("Uncapped", "0"),
    ("15", "15"),
    ("20", "20"),
    ("30", "30"),
    ("40", "40"),
    ("45", "45"),
    ("60", "60"),
    ("70", "70"),
    ("75", "75"),
    ("90", "90"),
    ("120", "120"),
    ("240", "240"),
];
pub const FOV: Links = &[
    ("Default", "default"),
    ("0.8", "0.8"),
    ("0.85", "0.85"),
    ("0.9", "0.9"),
    ("0.95", "0.95"),
    ("1.0", "1.0"),
    ("1.05", "1.05"),
    ("1.1", "1.1"),
    ("1.15", "1.15"),
    ("1.2", "1.2"),
    ("1.25", "1.25"),
    ("1.3", "1.3"),
    ("1.35", "1.35"),
    ("1.4", "1.4"),
    ("1.45", "1.45"),
    ("1.5", "1.5"),
    ("1.55", "1.55"),
    ("1.6", "1.6"),
    ("1.65", "1.65"),
    ("1.7", "1.7"),
    ("1.75", "1.75"),
    ("1.8", "1.8"),
    ("1.85", "1.85"),
    ("1.9", "1.9"),
    ("1.95", "1.95"),
    ("2.0", "2.0"),
];
pub const ANTI_LAG: Links = &[("Off", "off"), ("On", "on")];

/// The game's value for the launcher's.
pub fn linked(links: Links, value: &str) -> Option<&'static str> {
    let hit = links
        .iter()
        .find(|(own, _)| own.eq_ignore_ascii_case(value));
    hit.map(|(_, game)| *game)
}

/// `Get-GameDisplay`.
pub fn game_display(value: &str) -> &'static str {
    linked(DISPLAY, value).unwrap_or("borderless")
}

/// `Get-GameResolution`.
pub fn game_resolution(value: &str) -> &'static str {
    linked(RESOLUTION, value).unwrap_or("default")
}

/// `Get-GameUltrawide`.
pub fn game_ultrawide(value: &str) -> &'static str {
    linked(ULTRAWIDE, value).unwrap_or("off")
}

/// `Get-GameQuality`.
pub fn game_quality(value: &str) -> &'static str {
    linked(QUALITY, value).unwrap_or("default")
}

/// `Get-GameFsrVersion`.
pub fn game_fsr_version(value: &str) -> &'static str {
    linked(FSR, value).unwrap_or("default")
}

/// The digit of `XeSS 3x` between `before` and `after`, whatever their case.
pub fn digit(value: &str, before: &str, after: &str) -> Option<u32> {
    let start = value.get(..before.len())?;
    let end = value.get(before.len() + 1..)?;
    let digit = value[before.len()..].chars().next()?.to_digit(10)?;
    (start.eq_ignore_ascii_case(before) && end.eq_ignore_ascii_case(after)).then_some(digit)
}

/// `Get-LinkedFrameGen FrameGen`: what the neural page's row shows for a pick on the frame generation page.
pub fn neural_frame_gen(pick: &str) -> String {
    let count = digit(pick, "XeSS ", "x (OptiScaler)")
        .filter(|n| matches!(n, 3 | 4))
        .or_else(|| digit(pick, "XeSS ", "x (AMD-NR)").filter(|n| matches!(n, 5 | 6)));
    count.map_or_else(|| "Off".to_owned(), |n| format!("XeFG {n}x"))
}

/// `Get-LinkedFrameGen AmdNrFgMode`: the pick on the frame generation page for one on the neural page.
pub fn plain_frame_gen(neural: &str) -> String {
    match digit(neural, "XeFG ", "x") {
        Some(n @ (5 | 6)) => format!("XeSS {n}x (AMD-NR)"),
        Some(n @ (3 | 4)) => format!("XeSS {n}x (OptiScaler)"),
        Some(2) => "XeSS 2x".to_owned(),
        _ if neural.eq_ignore_ascii_case("FSR-FG 2x") => "FSR 2x".to_owned(),
        _ => "Off".to_owned(),
    }
}

/// `Set-FrameGenKey`: the frame generation line of the game's file from what the launch runs, after its fallbacks.
/// The ones F10 does not know (XeSS 3x and 4x, OptiScaler, ANR) are `default`, which it leaves as started.
pub fn set_frame_gen_key(plan: &mut Plan) {
    let suite = plan.opti.is_some() || plan.amdnr.is_some();
    plan.game
        .set("frame_gen", if suite { "default" } else { runs(&plan.env) });
}

fn runs(env: &Pairs) -> &'static str {
    let is = |name: &str, value: &str| env.text(name).eq_ignore_ascii_case(value);
    if is("JAXE_XESS_FG", "2") {
        "xess 2x"
    } else if !env.text("JAXE_XESS_FG").is_empty() {
        "default"
    } else if is("JAXE_FRAME_GENERATOR", "fsr") && is("JAXE_FRAME_GENERATION", "2x") {
        "fsr 3.1 2x"
    } else if !env.text("JAXE_FRAME_GENERATION").is_empty() {
        "default"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_on_one_page_is_the_same_on_the_other() {
        for (plain, neural) in [
            ("XeSS 3x (OptiScaler)", "XeFG 3x"),
            ("XeSS 4x (OptiScaler)", "XeFG 4x"),
            ("XeSS 5x (AMD-NR)", "XeFG 5x"),
            ("XeSS 6x (AMD-NR)", "XeFG 6x"),
        ] {
            assert_eq!(neural_frame_gen(plain), neural);
            assert_eq!(plain_frame_gen(neural), plain);
        }
        // jaxe's own generators are not the suite's.
        assert_eq!(neural_frame_gen("XeSS 2x"), "Off");
        assert_eq!(neural_frame_gen("XeSS 5x (OptiScaler)"), "Off");
        assert_eq!(plain_frame_gen("XeFG 2x"), "XeSS 2x");
        assert_eq!(plain_frame_gen("FSR-FG 2x"), "FSR 2x");
        assert_eq!(plain_frame_gen("XeFG 7x"), "Off");
    }

    #[test]
    fn a_pick_that_is_not_plain_text_has_no_count() {
        for odd in ["", "XeSS", "XeSS ", "XeSS ３x", "XeSS xx", "é"] {
            assert_eq!(digit(odd, "XeSS ", "x"), None, "{odd}");
        }
    }
}
