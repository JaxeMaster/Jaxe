//! The profile cards: one for each series of graphics cards.

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use super::{not_saved, told};
use crate::actions::{Refusal, Reply, reply};
use crate::ctx::Ctx;
use crate::hardware::{Gen, Hardware};
use crate::schema::schema;
use crate::settings::Settings;
use crate::ui::Kind;

/// `$SeriesProfiles`.
pub const SERIES: [&str; 4] = ["RX 9000", "RX 7000", "RX 6000", "Other"];

/// `playProfile`: what the cards and the note under them show.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Profile {
    /// `Get-SeriesProfile`: the one in use, picked or this PC's.
    pub picked: &'static str,
    /// This PC's, when its card is known.
    pub own: Option<&'static str>,
    /// The card *Other* stands for this PC's RX 400 or 500 and means its automatic profile.
    pub polaris: bool,
    /// `Get-Profile` is *Low end*.
    low: bool,
    /// Under 8 GB of video memory, where Series S helps.
    small: bool,
}

/// `Get-Series`.
pub fn series(hardware: &Hardware) -> &'static str {
    match hardware.generation {
        Gen::Rdna4 => "RX 9000",
        Gen::Rdna3 | Gen::Rdna35 => "RX 7000",
        Gen::Rdna2 => "RX 6000",
        Gen::Polaris => "RX 400/500",
        Gen::Other => "Other",
    }
}

/// The card that shows this PC's series. An RX 400 or 500 has none of its own, it shows on *Other*.
fn card(hardware: &Hardware) -> &'static str {
    match hardware.generation {
        Gen::Polaris => "Other",
        _ => series(hardware),
    }
}

/// `Get-Profile`: video memory decides; RAM only below 16 GB (a 16 GB PC reports about 15.9).
pub fn tier(hardware: &Hardware, settings: &Settings) -> &'static str {
    static LAPTOPS: OnceLock<[Regex; 2]> = OnceLock::new();
    let [always, updated] = LAPTOPS.get_or_init(|| {
        let pattern = |text| Regex::new(text).expect("a valid pattern");
        [
            pattern(r"(?i)RX\s*\d{4}\s*M\b|Radeon\s*\d{3}M|8\d0M"),
            pattern(r"(?i)RX\s*\d{4}\s*S\b|\bLaptop GPU\b"),
        ]
    });
    let laptop = always.is_match(&hardware.gpu)
        || !settings.is("ProfileRules", "Classic") && updated.is_match(&hardware.gpu);
    if hardware.vram_gb < 10 || hardware.ram_gb < 15 || laptop {
        "Low end"
    } else {
        "High end"
    }
}

pub fn read(hardware: &Hardware, settings: &Settings) -> Profile {
    let saved = settings.get("Profile");
    let picked = SERIES.iter().find(|s| s.eq_ignore_ascii_case(saved));
    Profile {
        picked: if settings.on("GenericProfile") {
            "Other"
        } else {
            picked.copied().unwrap_or_else(|| card(hardware))
        },
        own: (!hardware.gpu.is_empty()).then(|| card(hardware)),
        polaris: hardware.generation == Gen::Polaris,
        low: tier(hardware, settings) == "Low end",
        small: (1..8).contains(&hardware.vram_gb) && hardware.classic_vram_gb.is_none(),
    }
}

pub fn tell(ctx: &Ctx) {
    let settings = ctx.settings();
    let hardware = ctx.machine.for_rules(&settings);
    ctx.fact("playProfile", &read(&hardware, &settings));
}

/// Picking a card puts every setting that has the choice *Profile* back to it, so that the profile's own values apply.
/// An ultrawide size stays: it has no such choice. *Other* on an RX 400 or 500 is its automatic profile.
pub fn pick(ctx: &Ctx, name: &str) -> Reply {
    let series = SERIES.iter().find(|s| **s == name);
    let mut picked = *series.ok_or(Refusal::Unknown)?;
    let hardware = ctx.machine.for_rules(&ctx.settings());
    if picked == "Other" && hardware.generation == Gen::Polaris {
        picked = "Auto";
    }
    let mut changes = vec![("Profile", picked), ("GenericProfile", "Off")];
    let follows = |key: &&str| schema().choices(key).iter().any(|c| c == "Profile");
    changes.extend(
        schema()
            .visible()
            .filter(follows)
            .map(|key| (key, "Profile")),
    );
    match ctx.change(&changes) {
        Ok(_) => reply(()),
        Err(error) => told(Kind::Warning, not_saved(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    fn card(gpu: &str, generation: Gen, vram_gb: u32) -> Hardware {
        Hardware {
            gpu: gpu.into(),
            generation,
            vram_gb,
            ram_gb: 32,
            ..Hardware::default()
        }
    }

    #[test]
    fn generic_profile_overrides_the_card_without_erasing_it() {
        let test = testing::ctx("generic-profile");
        let pc = card("AMD Radeon RX 7800 XT", Gen::Rdna3, 16);
        test.change(&[("GenericProfile", "On"), ("Profile", "RX 7000")])
            .unwrap();
        assert_eq!(read(&pc, &test.settings()).picked, "Other");
        assert_eq!(test.settings().get("Profile"), "RX 7000");
        test.change(&[("GenericProfile", "Off")]).unwrap();
        assert_eq!(read(&pc, &test.settings()).picked, "RX 7000");
        test.change(&[("GenericProfile", "On")]).unwrap();
        pick(&test, "RX 9000").unwrap();
        assert_eq!(test.settings().get("GenericProfile"), "Off");
        assert_eq!(read(&pc, &test.settings()).picked, "RX 9000");
    }

    #[test]
    fn the_card_of_this_pc_is_in_use_until_another_is_picked() {
        let test = testing::ctx("play-profile");
        let pc = card("AMD Radeon RX 7800 XT", Gen::Rdna3, 16);
        let settings = test.settings();
        let now = read(&pc, &settings);
        assert_eq!(
            (now.picked, now.own, now.low),
            ("RX 7000", Some("RX 7000"), false)
        );
        // The file may have it in another case, as PowerShell compares.
        test.change(&[("Profile", "rx 6000")]).unwrap();
        let settings = test.settings();
        let now = read(&pc, &settings);
        assert_eq!((now.picked, now.own), ("RX 6000", Some("RX 7000")));
        assert_eq!(read(&Hardware::default(), &settings).own, None);
    }

    #[test]
    fn a_polaris_card_shows_on_other_and_picking_that_follows_the_pc() {
        let test = testing::ctx("play-polaris");
        let pc = card("AMD Radeon RX 580 2048SP", Gen::Polaris, 8);
        let shown = |settings: &Settings| {
            let now = read(&pc, settings);
            (now.picked, now.own, now.polaris)
        };
        assert_eq!(shown(&test.settings()), ("Other", Some("Other"), true));
        test.machine.set(pc.clone());
        pick(&test, "RX 6000").unwrap();
        assert_eq!(test.settings().get("Profile"), "RX 6000");
        assert_eq!(shown(&test.settings()), ("RX 6000", Some("Other"), true));
        pick(&test, "Other").unwrap();
        assert_eq!(test.settings().get("Profile"), "Auto");
        // Any other card that has no series of its own keeps the name.
        let nvidia = card("NVIDIA GeForce RTX 4070", Gen::Other, 12);
        assert!(!read(&nvidia, &test.settings()).polaris);
        test.machine.set(nvidia);
        pick(&test, "Other").unwrap();
        assert_eq!(test.settings().get("Profile"), "Other");
    }

    #[test]
    fn only_a_small_card_that_was_really_measured_is_offered_series_s() {
        let test = testing::ctx("play-small");
        let settings = test.settings();
        let small = |hardware: &Hardware| read(hardware, &settings).small;
        assert!(small(&card("Radeon RX 6500 XT", Gen::Rdna2, 4)));
        assert!(!small(&card("Radeon RX 6600", Gen::Rdna2, 8)));
        assert!(!small(&card("", Gen::Other, 0)));
        let capped = Hardware {
            classic_vram_gb: Some(4),
            ..card("Radeon RX 7900 XTX", Gen::Rdna3, 4)
        };
        assert!(!small(&capped));
    }

    #[test]
    fn picking_a_card_resets_what_follows_the_profile_and_nothing_else() {
        let test = testing::ctx("play-pick");
        let own = [
            ("Resolution", "1440p"),
            ("Ultrawide", "3440x1440 (21:9)"),
            ("D_reflection_quality", "ultra"),
            ("Upscaler", "XeSS"),
            ("Overlay", "On"),
            ("Extra", "JAXE_A=1"),
        ];
        test.change(&own).unwrap();
        pick(&test, "RX 9000").unwrap();
        let settings = test.settings();
        assert_eq!(settings.get("Profile"), "RX 9000");
        assert_eq!(settings.get("Resolution"), "Profile");
        assert_eq!(settings.get("D_reflection_quality"), "Profile");
        for (key, value) in [own[1], own[4], own[5]] {
            assert_eq!(settings.get(key), value, "{key}");
        }
        assert_eq!(pick(&test, "RX 5000"), Err(Refusal::Unknown));
        assert_eq!(pick(&test, "Auto"), Err(Refusal::Unknown));
    }
}
