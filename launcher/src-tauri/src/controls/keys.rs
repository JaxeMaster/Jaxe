//! The keys as `bindings.ini` names them, by their Windows key codes: `key` and `vk_name` of the engine's
//! `gameinput/mnk.rs`. The tests compare the names with its source.

pub const WHEEL_UP: u8 = 0x0E;
pub const WHEEL_DOWN: u8 = 0x0F;

const NAMED: [(&str, u8); 26] = [
    ("Mouse1", 1),
    ("Mouse2", 2),
    ("Mouse3", 4),
    ("Mouse4", 5),
    ("Mouse5", 6),
    ("Backspace", 8),
    ("Tab", 9),
    ("Enter", 13),
    ("WheelUp", WHEEL_UP),
    ("WheelDown", WHEEL_DOWN),
    ("Shift", 16),
    ("Ctrl", 17),
    ("Alt", 18),
    ("CapsLock", 20),
    ("Esc", 27),
    ("Space", 32),
    ("PageUp", 33),
    ("PageDown", 34),
    ("End", 35),
    ("Home", 36),
    ("Left", 37),
    ("Up", 38),
    ("Right", 39),
    ("Down", 40),
    ("Insert", 45),
    ("Delete", 46),
];

/// A number of a few digits. The engine also reads `F+1`, as `u8` does.
fn number(text: &str) -> Option<u8> {
    let text = text.strip_prefix('+').unwrap_or(text);
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())?
}

pub fn key(name: &str) -> Option<u8> {
    let name = name.trim();
    if let [one] = name.as_bytes()
        && one.is_ascii_alphanumeric()
    {
        return Some(one.to_ascii_uppercase());
    }
    let named = NAMED.iter().find(|(own, _)| own.eq_ignore_ascii_case(name));
    if let Some(&(_, vk)) = named {
        return Some(vk);
    }
    let lower = name.to_ascii_lowercase();
    if lower == "caps" {
        return Some(20);
    }
    if let Some(hex) = lower.strip_prefix("0x") {
        let vk = u8::from_str_radix(hex, 16).ok();
        return vk.filter(|vk| (1..255).contains(vk));
    }
    if let Some(digit) = lower
        .strip_prefix("numpad")
        .or_else(|| lower.strip_prefix("num"))
    {
        let digit = number(digit).filter(|n| digit.len() == 1 && *n < 10);
        return digit.map(|n| 0x60 + n);
    }
    let place = lower.strip_prefix('f').and_then(number);
    place.filter(|n| (1..=12).contains(n)).map(|n| 0x6F + n)
}

pub fn name(vk: u8) -> String {
    // The keys on the left and the right have codes of their own, and one name.
    let vk = match vk {
        0xA0 | 0xA1 => 16,
        0xA2 | 0xA3 => 17,
        0xA4 | 0xA5 => 18,
        _ => vk,
    };
    if let Some((name, _)) = NAMED.iter().find(|(_, own)| *own == vk) {
        return (*name).to_owned();
    }
    match vk {
        b'0'..=b'9' | b'A'..=b'Z' => char::from(vk).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        _ => format!("0x{vk:02X}"),
    }
}

/// Whether the game acts on this key for this control. It reads the sticks and the camera from the keyboard only, and
/// what is held for a while never from the wheel. F10 and the Windows keys never reach a control.
pub fn fits(control: &str, vk: u8) -> bool {
    let wheel = matches!(vk, WHEEL_UP | WHEEL_DOWN);
    let mouse = matches!(vk, 1..=6);
    let stick = control.starts_with("Move") || control.starts_with("Look") || control == "Camera";
    let held = [
        "LightLT", "LightRT", "LTLess", "LTMore", "RTLess", "RTMore", "FullRT",
    ];
    let held = held.contains(&control) || control == "RightStickMouse";
    !(matches!(vk, 0x5B | 0x5C | 0x79) || stick && (mouse || wheel) || held && wheel)
}

/// What the key without a name of its own has printed on it, with the keyboard layout of now.
#[cfg(windows)]
pub fn printed(vk: u8, scan: u16) -> Option<String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MAPVK_VK_TO_CHAR, MAPVK_VSC_TO_VK, MapVirtualKeyW,
    };
    // SAFETY: only asks the keyboard layout.
    let found = unsafe {
        let vk = if scan == 0 {
            vk.into()
        } else {
            MapVirtualKeyW(scan.into(), MAPVK_VSC_TO_VK)
        };
        MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR)
    };
    // The highest bit marks a key that waits for the next letter, such as an accent.
    let letter = char::from_u32(found & 0xFFFF)?;
    (!letter.is_control() && !letter.is_whitespace()).then(|| letter.to_uppercase().collect())
}

#[cfg(not(windows))]
pub fn printed(_: u8, _: u16) -> Option<String> {
    None
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::path::Path;

    use regex::Regex;

    use super::*;

    pub fn engine() -> String {
        let path = "../../crates/jaxe-hle/src/modules/gameinput/mnk.rs";
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        // A checkout on Windows can have its line ends.
        fs::read_to_string(source).unwrap().replace("\r\n", "\n")
    }

    #[test]
    fn every_name_the_engine_reads_is_the_same_key_here() {
        let source = engine();
        let table = &source[source.find("fn key(name: &str)").unwrap()..];
        let table = &table[..table.find("_ => return None").unwrap()];
        let line = Regex::new(r#"(?m)^\s*("[A-Z0-9" |]+") => (\w+),"#).unwrap();
        let mut seen = 0;
        for found in line.captures_iter(table) {
            let vk = match &found[2] {
                "WHEEL_UP" => WHEEL_UP,
                "WHEEL_DOWN" => WHEEL_DOWN,
                hex if hex.starts_with("0x") => u8::from_str_radix(&hex[2..], 16).unwrap(),
                plain => plain.parse().unwrap(),
            };
            for name in found[1].split('|') {
                assert_eq!(key(name.trim().trim_matches('"')), Some(vk), "{name}");
                seen += 1;
            }
        }
        assert_eq!(seen, 47);
    }

    #[test]
    fn every_key_is_written_as_the_engine_writes_it_and_read_again() {
        for vk in 1..255 {
            let same = match vk {
                0xA0 | 0xA1 => 16,
                0xA2 | 0xA3 => 17,
                0xA4 | 0xA5 => 18,
                _ => vk,
            };
            assert_eq!(key(&name(vk)), Some(same), "{vk}");
        }
        let source = engine();
        let table = &source[source.find("fn vk_name(vk: u8)").unwrap()..];
        let table = &table[..table.find("0x60..=0x69").unwrap()];
        let line = Regex::new(r#"(?m)^\s*(\w+)[^=\n]* => "(\w+)"\.to_owned"#).unwrap();
        let mut seen = 0;
        for found in line.captures_iter(table) {
            let vk = match &found[1] {
                "WHEEL_UP" => WHEEL_UP,
                "WHEEL_DOWN" => WHEEL_DOWN,
                plain => plain.parse().unwrap(),
            };
            assert_eq!(name(vk), &found[2]);
            seen += 1;
        }
        assert_eq!(seen, NAMED.len());
    }

    #[test]
    fn what_is_no_key_has_no_code() {
        for none in [
            "", "F0", "F13", "F++1", "F-1", "Num10", "Num+1", "Num", "0x00", "0xFF", "0x", "ß",
            "Mouse6", "Jump",
        ] {
            assert_eq!(key(none), None, "{none}");
        }
        assert_eq!(
            [key(" q "), key("f12"), key("NUMPAD7"), key("0x1b")],
            [Some(b'Q'), Some(0x7B), Some(0x67), Some(27)]
        );
        // The engine's numbers are Rust's, with a sign.
        assert_eq!([key("F+1"), key("0x+1b")], [Some(0x70), Some(27)]);
    }

    #[test]
    fn a_control_only_takes_what_the_game_reads_for_it() {
        assert!(
            fits("RT", 1) && fits("LB", WHEEL_UP) && fits("MoveUp", b'W') && fits("LightRT", 5)
        );
        assert!(!fits("MoveUp", 5) && !fits("LookLeft", WHEEL_UP) && !fits("Camera", 4));
        assert!(!fits("RightStickMouse", WHEEL_DOWN) && fits("RightStickMouse", 2));
        assert!(!fits("RT", 0x79) && !fits("RT", 0x5B));
    }
}
