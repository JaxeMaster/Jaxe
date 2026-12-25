//! What a story save says about itself: the title of the game's load menu, the completion and when it was saved.
//!
//! The layout is the one the launcher of ViCity reads (`launcher/src-tauri/src/saves.rs` at 9f67fe2,
//! <https://github.com/saka-at/vicity>, GPL-3.0-or-later). A version of a slot holds the save as file `0`, and its first
//! 0x170 bytes are not encrypted:
//!
//! ```text
//!   0x000  "ASAV"
//!   0x008  u32 kind: 1 is a story save
//!   0x020  u64 when the game saved, Unix seconds (UTC)
//!   0x028  the title of the load menu, UTF-16LE, 128 units
//!   0x128  the slot's name, ASCII ("SARC0003")
//!   0x150  u32 0x10000 on a save the game made by itself
//!   0x158  f32 completion in percent
//!   0x15C  u32 the slot's number (0-14 manual saves, 15 the autosave)
//! ```
//!
//! Only these bytes are read and nothing is written. The file comes from anywhere, so whatever is not as expected
//! gives nothing, and the slot is shown by its name.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime};

const LENGTH: usize = 0x170;
const STORY: u32 = 1;
/// The slot the game saves to by itself. The mark at 0x150 does not say it: it stays on a copy of that save in
/// another slot, as in the preset `progress-70`.
const AUTOSAVE: u32 = 15;
/// 1 January 2020, before any save of the game.
const EARLIEST: u64 = 1_577_836_800;
/// How far ahead of this PC's clock a save may be: time zones and a clock that is a little off.
const AHEAD: Duration = Duration::from_secs(2 * 24 * 60 * 60);
/// The longest title that is shown, in characters.
const LONGEST: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub title: String,
    pub percent: f32,
    pub saved: SystemTime,
    pub autosave: bool,
}

/// What the save in this version of the slot `name` says. Nothing when `0` itself is a link or not a file. The folders
/// above it may be links, as for the manifest beside it.
pub fn read(version: &Path, name: &str, now: SystemTime) -> Option<About> {
    let path = version.join("0");
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut raw = [0; LENGTH];
    // Without a buffer, which would read on.
    File::open(path).ok()?.read_exact(&mut raw).ok()?;
    parse(&raw, name, now)
}

fn parse(raw: &[u8; LENGTH], name: &str, now: SystemTime) -> Option<About> {
    let number = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
    if &raw[..4] != b"ASAV" || number(0x8) != STORY {
        return None;
    }
    // The save of another slot in this folder is not what the game would load here.
    let named = raw[0x128..0x150].split(|byte| *byte == 0).next()?;
    let slot: u32 = name.get(4..)?.parse().ok()?;
    if !named.eq_ignore_ascii_case(name.as_bytes()) || number(0x15C) != slot {
        return None;
    }
    let seconds = u64::from(number(0x20)) | u64::from(number(0x24)) << 32;
    let saved = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?;
    if seconds < EARLIEST || saved > now.checked_add(AHEAD)? {
        return None;
    }
    let percent = f32::from_le_bytes([raw[0x158], raw[0x159], raw[0x15A], raw[0x15B]]);
    if !(0.0..=100.0).contains(&percent) {
        return None;
    }
    let units = raw[0x28..0x128]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|unit| *unit != 0);
    Some(About {
        title: title(&String::from_utf16_lossy(&units.collect::<Vec<_>>()))?,
        // Not -0, which would be shown with its sign.
        percent: percent.max(0.0),
        saved,
        autosave: slot == AUTOSAVE,
    })
}

/// One line of plain text: no control or invisible characters, no runs of spaces, and not longer than `LONGEST`.
fn title(text: &str) -> Option<String> {
    let spaced: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    let words: Vec<_> = spaced.split(' ').filter(|word| !word.is_empty()).collect();
    let line = words.join(" ");
    if line.is_empty() {
        return None;
    }
    if line.chars().count() <= LONGEST {
        return Some(line);
    }
    let cut: String = line.chars().take(LONGEST - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// Characters that show nothing but change how the text around them is laid out or read.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{ffa0}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::files::TempDir;

    /// Shortly after the saves below.
    const NOW: u64 = 1_800_000_000;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(NOW)
    }

    /// The start of a made-up story save. The rest of a real one is encrypted.
    pub fn header(name: &str, title: &str, percent: f32, seconds: u64) -> Vec<u8> {
        let mut raw = vec![0; LENGTH];
        raw[..4].copy_from_slice(b"ASAV");
        raw[0x8..0xC].copy_from_slice(&STORY.to_le_bytes());
        raw[0x20..0x28].copy_from_slice(&seconds.to_le_bytes());
        for (unit, at) in title.encode_utf16().take(128).zip((0x28..).step_by(2)) {
            raw[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        raw[0x128..0x128 + name.len()].copy_from_slice(name.as_bytes());
        let slot: u32 = name[4..].parse().unwrap();
        let mark: u32 = if slot == AUTOSAVE { 0x10000 } else { 0 };
        raw[0x150..0x154].copy_from_slice(&mark.to_le_bytes());
        raw[0x158..0x15C].copy_from_slice(&percent.to_le_bytes());
        raw[0x15C..0x160].copy_from_slice(&slot.to_le_bytes());
        raw
    }

    fn parsed(raw: &[u8], name: &str) -> Option<About> {
        parse(raw.try_into().unwrap(), name, now())
    }

    #[test]
    fn a_manual_save_and_the_autosave_say_what_the_load_menu_shows() {
        let manual = parsed(
            &header("SARC0003", "Gone Fishing", 2.97, NOW - 60),
            "SARC0003",
        );
        let expected = About {
            title: "Gone Fishing".to_owned(),
            percent: 2.97,
            saved: SystemTime::UNIX_EPOCH + Duration::from_secs(NOW - 60),
            autosave: false,
        };
        assert_eq!(manual, Some(expected));
        let raw = header("SARC0015", "(Autosave) Company Cars", 100.0, NOW);
        let auto = parsed(&raw, "sarc0015").unwrap();
        assert!(auto.autosave && auto.percent == 100.0);
        assert_eq!(auto.title, "(Autosave) Company Cars");

        // A copy of an autosave in another slot keeps the mark and is a manual save.
        let mut copy = header("SARC0001", "Imported save", 70.29, NOW);
        copy[0x150..0x154].copy_from_slice(&0x10000_u32.to_le_bytes());
        assert!(!parsed(&copy, "SARC0001").unwrap().autosave);
        let zero = parsed(&header("SARC0002", "Start", -0.0, NOW), "SARC0002").unwrap();
        assert!(zero.percent == 0.0 && zero.percent.is_sign_positive());
        // A title of 128 units has no end mark.
        let full = parsed(&header("SARC0000", &"ä".repeat(128), 0.0, NOW), "SARC0000");
        assert_eq!(full.unwrap().title.chars().count(), LONGEST);
    }

    #[test]
    fn a_header_that_is_not_as_expected_gives_nothing() {
        let good = header("SARC0003", "Day Release", 42.5, NOW);
        assert!(parsed(&good, "SARC0003").is_some());
        let with = |at: usize, bytes: &[u8]| {
            let mut raw = good.clone();
            raw[at..at + bytes.len()].copy_from_slice(bytes);
            parsed(&raw, "SARC0003")
        };
        let bad = [
            ("no ASAV", with(0, b"ASAW")),
            ("another kind", with(0x8, &2_u32.to_le_bytes())),
            ("no kind", with(0x8, &0_u32.to_le_bytes())),
            ("above 100 percent", with(0x158, &100.5_f32.to_le_bytes())),
            ("below 0 percent", with(0x158, &(-0.5_f32).to_le_bytes())),
            ("no number", with(0x158, &f32::NAN.to_le_bytes())),
            ("endless", with(0x158, &f32::INFINITY.to_le_bytes())),
            ("no time", with(0x20, &0_u64.to_le_bytes())),
            ("before the game", with(0x20, &(EARLIEST - 1).to_le_bytes())),
            ("days ahead", with(0x20, &(NOW + 3 * 86400).to_le_bytes())),
            ("the end of time", with(0x20, &u64::MAX.to_le_bytes())),
            ("another slot's name", with(0x128, b"SARC0004")),
            ("a longer name", with(0x128, b"SARC00030")),
            ("another slot's number", with(0x15C, &4_u32.to_le_bytes())),
            ("no title", with(0x28, &[0; 2])),
            ("a title of spaces", with(0x28, &[0x20, 0, 0x09, 0, 0, 0])),
        ];
        for (what, found) in bad {
            assert_eq!(found, None, "{what}");
        }
        // A clock that is a day off, or another time zone, is nothing odd.
        assert!(with(0x20, &(NOW + 86400).to_le_bytes()).is_some());
        // The folder says which slot it is.
        assert_eq!(parsed(&good, "SARC0004"), None);
        assert_eq!(parsed(&good, "Player"), None);
        assert_eq!(parsed(&good, "SARC"), None);
    }

    #[test]
    fn a_title_is_one_line_of_plain_text_of_a_length_that_fits() {
        let shown = |text: &str| {
            let raw = header("SARC0003", text, 1.0, NOW);
            parsed(&raw, "SARC0003").map(|about| about.title)
        };
        let long = shown(&"Long title ".repeat(11)).unwrap();
        assert_eq!(long.chars().count(), LONGEST);
        assert!(long.starts_with("Long title Long") && long.ends_with('…'));
        // Line ends, tabs, an escape, a bell, a delete and a C1 control.
        let controls = shown("  Day\r\nRelease\t\u{1b}[31m\u{7}one\u{7f}\u{85}two  ");
        assert_eq!(controls.as_deref(), Some("Day Release [31mone two"));
        // Text that would turn the line around or hide in it.
        let hidden = shown("a\u{202e}b\u{200b}c\u{2066}d\u{feff}e\u{2028}f\u{ad}g");
        assert_eq!(hidden.as_deref(), Some("abcde fg"));
        // Markup is text like any other; the window shows it as text.
        let markup = shown("<img src=x onerror=alert(1)>");
        assert_eq!(markup.as_deref(), Some("<img src=x onerror=alert(1)>"));
        // Half of a pair of UTF-16 units is a character that cannot be shown.
        let mut raw = header("SARC0003", "ab", 1.0, NOW);
        raw[0x2A..0x2C].copy_from_slice(&0xD800_u16.to_le_bytes());
        assert_eq!(parsed(&raw, "SARC0003").unwrap().title, "a\u{fffd}");
        // Nothing to see is no title.
        assert_eq!(
            shown("\u{1}\u{200b}\u{3164}\u{2800} \u{115f}\u{ffa0}"),
            None
        );
    }

    #[test]
    fn only_the_start_of_a_real_file_is_read() {
        let dir = TempDir::new("header").unwrap();
        let version = dir.path().join("v1");
        fs::create_dir_all(&version).unwrap();
        let raw = header("SARC0003", "Day Release", 42.5, NOW);
        // Exactly the header is enough, and a byte less is not.
        fs::write(version.join("0"), &raw).unwrap();
        assert!(read(&version, "SARC0003", now()).is_some());
        fs::write(version.join("0"), &raw[..LENGTH - 1]).unwrap();
        assert_eq!(read(&version, "SARC0003", now()), None);
        fs::write(version.join("0"), "").unwrap();
        assert_eq!(read(&version, "SARC0003", now()), None);
        fs::remove_file(version.join("0")).unwrap();
        assert_eq!(read(&version, "SARC0003", now()), None);
        // Neither a folder nor a link is opened.
        fs::create_dir(version.join("0")).unwrap();
        assert_eq!(read(&version, "SARC0003", now()), None);
        fs::remove_dir(version.join("0")).unwrap();
        #[cfg(unix)]
        {
            fs::write(dir.path().join("elsewhere"), &raw).unwrap();
            std::os::unix::fs::symlink(dir.path().join("elsewhere"), version.join("0")).unwrap();
            assert_eq!(read(&version, "SARC0003", now()), None);
        }
    }
}
