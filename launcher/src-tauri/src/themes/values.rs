//! Which values a theme may have. Whoever made the theme is a stranger, so each kind is a short list of what is
//! allowed. `src/theme/tokens.ts` is the same for the window; `tests/theme-values.json` and `theme-edges.json` keep the
//! two together.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Characters of a font list and of a gradient.
const LONGEST_FONT: usize = 200;
const LONGEST_GRADIENT: usize = 2000;
/// Bytes of a picture, and how many pixels it may have: a small file can unpack to gigabytes.
pub const LARGEST_IMAGE: usize = 8 << 20;
const MOST_PIXELS: u64 = 50_000_000;

const GRADIENTS: [&str; 6] = [
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "repeating-conic-gradient",
];
const COLORS: [&str; 5] = ["rgb", "rgba", "hsl", "hsla", "color-mix"];

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn is_color(text: &str) -> bool {
    let hex = text.strip_prefix('#').unwrap_or_default();
    matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The colour as the engine reads it, `#RRGGBB`. `None` for one that can be seen through.
pub fn plain_color(text: &str) -> Option<String> {
    if !is_color(text) {
        return None;
    }
    let hex = text[1..].to_ascii_uppercase();
    match hex.len() {
        3 => Some(
            hex.chars()
                .fold("#".to_owned(), |all, c| all + &format!("{c}{c}")),
        ),
        6 => Some(format!("#{hex}")),
        _ => None,
    }
}

/// Red, green, blue and how solid it is, each 0 to 1.
fn parts(color: &str) -> Option<[f64; 4]> {
    let short = plain_color(color);
    let hex = short.as_deref().unwrap_or(color);
    if !is_color(hex) {
        return None;
    }
    let part = |at: usize| {
        let two = hex.get(at..at + 2).unwrap_or("ff");
        u8::from_str_radix(two, 16).map_or(0.0, |n| f64::from(n) / 255.0)
    };
    Some([1, 3, 5, 7].map(part))
}

/// How well a text can be told from the colours under it, the lowest first: 1 to 21, as WCAG counts. What is under a
/// colour one can see through is not known, so it is the worse of black and white.
pub fn contrast(text: &str, under: &[&str]) -> f64 {
    let Some(text) = parts(text) else { return 1.0 };
    let over = |under: [f64; 3], [r, g, b, solid]: [f64; 4]| {
        let [r2, g2, b2] = under;
        [(r, r2), (g, g2), (b, b2)].map(|(top, low)| top * solid + low * (1.0 - solid))
    };
    let bright = |color: [f64; 3]| {
        let [r, g, b] = color.map(|n| {
            if n <= 0.04045 {
                n / 12.92
            } else {
                ((n + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let on = |ground: f64| {
        let layers = under.iter().filter_map(|color| parts(color));
        let back = layers.fold([ground; 3], over);
        let (front, back) = (bright(over(back, text)), bright(back));
        front.max(back) / front.min(back)
    };
    on(0.0).min(on(1.0))
}

/// Names of fonts with commas between them.
pub fn is_font(text: &str) -> bool {
    let allowed = |c: char| c.is_alphanumeric() || " ,\"'-".contains(c);
    let is_name = |name: &str| !name.trim_matches([' ', '"', '\'']).is_empty();
    text.encode_utf16().count() <= LONGEST_FONT
        && text.chars().all(allowed)
        && text.split(',').all(is_name)
}

/// Gradients of colours, with commas between them. No other function, so nothing is loaded or read.
pub fn is_gradient(text: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b" \t\r\n#.,%+-/()".contains(&b);
    if text.len() > LONGEST_GRADIENT || !text.bytes().all(allowed) {
        return false;
    }
    let mut depth = 0;
    // What is outside of all brackets, with one of them for each gradient.
    let mut outside = String::new();
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'(' => {
                let no_name = |c: char| !c.is_ascii_alphabetic() && c != '-';
                let start = text[..at].rfind(no_name).map_or(0, |before| before + 1);
                let name = text[start..at].to_ascii_lowercase();
                let known: &[&str] = if depth == 0 { &GRADIENTS } else { &COLORS };
                if !known.contains(&name.as_str()) {
                    return false;
                }
                if depth == 0 {
                    outside.truncate(outside.len() - name.len());
                    outside.push('(');
                }
                depth += 1;
            }
            b')' if depth == 0 => return false,
            b')' => depth -= 1,
            _ if depth == 0 && !byte.is_ascii_whitespace() => outside.push(byte.into()),
            _ => {}
        }
    }
    depth == 0 && outside.split(',').all(|one| one == "(")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// More bytes or more pixels than allowed.
    Large,
    /// No PNG, JPEG, WebP or GIF, or not whole.
    Other,
}

/// What is wrong with a picture in a theme: a `data:` address of one of the four kinds, never another address.
pub fn image_problem(text: &str) -> Option<Picture> {
    let Some((kind, code)) = text
        .strip_prefix("data:image/")
        .and_then(|rest| rest.split_once(";base64,"))
    else {
        return Some(Picture::Other);
    };
    if code.len() > LARGEST_IMAGE.div_ceil(3) * 4 {
        return Some(Picture::Large);
    }
    let Ok(bytes) = STANDARD.decode(code) else {
        return Some(Picture::Other);
    };
    match picture(&bytes) {
        Ok(found) if found == kind => None,
        Ok(_) => Some(Picture::Other),
        Err(problem) => Some(problem),
    }
}

/// A picture file as a theme holds it.
pub fn image(bytes: &[u8]) -> Result<String, Picture> {
    let kind = picture(bytes)?;
    Ok(format!(
        "data:image/{kind};base64,{}",
        STANDARD.encode(bytes)
    ))
}

/// The kind of a picture by its own first bytes, once its size is allowed.
fn picture(bytes: &[u8]) -> Result<&'static str, Picture> {
    if bytes.len() > LARGEST_IMAGE {
        return Err(Picture::Large);
    }
    let (kind, size) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("png", png(bytes))
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ("gif", gif(bytes))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        ("jpeg", jpeg(bytes))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        ("webp", webp(bytes))
    } else {
        return Err(Picture::Other);
    };
    match size {
        Some((width, height)) if width == 0 || height == 0 => Err(Picture::Other),
        Some((width, height)) if u64::from(width) * u64::from(height) > MOST_PIXELS => {
            Err(Picture::Large)
        }
        Some(_) => Ok(kind),
        None => Err(Picture::Other),
    }
}

/// A number of up to four bytes, the highest first.
fn number(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |sum, byte| sum << 8 | u32::from(*byte))
}

/// The same with the lowest first.
fn number_back(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .rev()
        .fold(0, |sum, byte| sum << 8 | u32::from(*byte))
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    (bytes.get(12..16)? == b"IHDR").then_some(())?;
    Some((number(bytes.get(16..20)?), number(bytes.get(20..24)?)))
}

fn gif(bytes: &[u8]) -> Option<(u32, u32)> {
    Some((
        number_back(bytes.get(6..8)?),
        number_back(bytes.get(8..10)?),
    ))
}

/// Goes from part to part up to the one that has the size.
fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        match *bytes.get(at + 1)? {
            0xff => at += 1,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let [height, width] = [bytes.get(at + 5..at + 7)?, bytes.get(at + 7..at + 9)?];
                return Some((number(width), number(height)));
            }
            0x01 | 0xd0..=0xd7 => at += 2,
            // The picture itself begins, or ends, without its size.
            0xd8..=0xda => return None,
            _ => {
                at += 2 + usize::try_from(number(bytes.get(at + 2..at + 4)?))
                    .ok()?
                    .max(2)
            }
        }
    }
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    let low = |from: usize, bits: u32| {
        let part = number_back(bytes.get(from..from + 2)?);
        Some(part & ((1 << bits) - 1))
    };
    match bytes.get(12..16)? {
        b"VP8 " => Some((low(26, 14)?, low(28, 14)?)),
        b"VP8L" => {
            let packed = number_back(bytes.get(21..25)?);
            Some(((packed & 0x3fff) + 1, (packed >> 14 & 0x3fff) + 1))
        }
        b"VP8X" => {
            let side = |from: usize| Some(number_back(bytes.get(from..from + 3)?) + 1);
            Some((side(24)?, side(27)?))
        }
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::Value;

    /// The smallest file that has a size.
    pub fn png_of(width: u32, height: u32, bytes: usize) -> Vec<u8> {
        let mut file = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        file.extend(width.to_be_bytes());
        file.extend(height.to_be_bytes());
        file.resize(bytes.max(33), 0);
        file
    }

    #[test]
    fn values_are_judged_as_in_the_window() {
        let fits = |kind: &str, value: &Value| {
            value.as_str().is_some_and(|text| match kind {
                "color" => is_color(text),
                "font" => is_font(text),
                "gradient" => is_gradient(text),
                _ => image_problem(text).is_none(),
            })
        };
        let list = |cases: &Value, kind: &str, name: &str| {
            let list = cases[kind][name].as_array().unwrap().clone();
            assert!(list.len() > 1, "{kind} {name}");
            list
        };
        let shared = include_str!("../../../tests/theme-values.json");
        let edges = include_str!("../../../tests/theme-edges.json");
        for file in [shared, edges] {
            let cases: Value = serde_json::from_str(file).unwrap();
            for kind in ["color", "font", "gradient", "image"] {
                // The pictures of the shared file are only their first bytes, which is enough for the window.
                let whole = kind != "image" || file == edges;
                for value in list(&cases, kind, "fits") {
                    assert_eq!(fits(kind, &value), whole, "{kind}: {value}");
                }
                for value in list(&cases, kind, "wrong") {
                    assert!(!fits(kind, &value), "{kind}: {value}");
                }
            }
        }
        let cases: Value = serde_json::from_str(edges).unwrap();
        for value in list(&cases, "image", "wrongInside") {
            assert!(!fits("image", &value), "{value}");
        }
        assert!(!is_font(&"a".repeat(201)) && is_font(&"é".repeat(200)));
        let long = format!("linear-gradient({}#fff,#000)", " ".repeat(2000));
        assert!(!is_gradient(&long));
    }

    #[test]
    fn a_color_for_the_engine_has_six_digits() {
        assert_eq!(plain_color("#28d7fe").as_deref(), Some("#28D7FE"));
        assert_eq!(plain_color("#2df").as_deref(), Some("#22DDFF"));
        for other in ["#28d7fe80", "red", "#28d7f", "#28D7FG", ""] {
            assert_eq!(plain_color(other), None, "{other}");
        }
    }

    #[test]
    fn contrast_is_counted_as_in_the_editor() {
        let is = |text: &str, under: &[&str], wanted: f64| {
            let found = contrast(text, under);
            assert!((found - wanted).abs() < 0.01, "{text} {under:?}: {found}");
        };
        is("#000", &["#ffffff"], 21.0);
        is("#777777", &["#fff"], 4.48);
        is("#fff", &["#fff"], 1.0);
        is("#ffffff00", &["#000"], 1.0);
        // On nothing at all, it may be the ground's own colour.
        is("#fff", &["#00000000"], 1.0);
        is("#fff", &["#000000", "#ffffff00"], 21.0);
        is("#fff", &["#ffffff", "#000000ff"], 21.0);
        is("none", &["#000"], 1.0);
    }

    #[test]
    fn a_picture_has_one_of_four_kinds_and_a_size_that_is_allowed() {
        let png = png_of(3840, 2160, 100);
        let text = image(&png).unwrap();
        assert!(text.starts_with("data:image/png;base64,iVBOR"));
        assert_eq!(image_problem(&text), None);
        assert_eq!(image(&png_of(60_000, 60_000, 100)), Err(Picture::Large));
        assert_eq!(
            image(&png_of(10, 10, LARGEST_IMAGE + 1)),
            Err(Picture::Large)
        );
        assert!(image(&png_of(10, 10, LARGEST_IMAGE)).is_ok());
        assert_eq!(image(&png_of(0, 10, 100)), Err(Picture::Other));
        for other in [
            &b""[..],
            b"<svg xmlns=",
            b"BM",
            b"\x89PNG\r\n\x1a\n",
            b"GIF89a",
            b"\xff\xd8\xff",
        ] {
            assert_eq!(image(other), Err(Picture::Other));
        }
        // Another kind than it says.
        assert!(image_problem(&text.replace("png", "gif")).is_some());
    }

    #[test]
    fn the_size_of_each_kind_is_found() {
        assert_eq!(gif(b"GIF89a\x02\x01\x03\x00"), Some((258, 3)));
        let jpeg_file =
            b"\xff\xd8\xff\xe0\x00\x04ab\xff\xff\xc4\x00\x02\xff\xc2\x00\x0b\x08\x01\x02\x03\x04";
        assert_eq!(jpeg(jpeg_file), Some((0x304, 0x102)));
        // A part that says it is empty does not keep it going round.
        assert_eq!(jpeg(b"\xff\xd8\xff\xe0\x00\x00\xff\xe0\x00\x00"), None);
        let webp_file = |kind: &[u8], rest: &[u8]| [b"RIFF\0\0\0\0WEBP", kind, rest].concat();
        let lossy = webp_file(b"VP8 ", b"\0\0\0\0\0\0\0\x9d\x01\x2a\x20\x03\x58\x02");
        assert_eq!(webp(&lossy), Some((800, 600)));
        let lossless = webp_file(b"VP8L", b"\0\0\0\0\x2f\x1f\xc3\x95\x00");
        assert_eq!(webp(&lossless), Some((800, 600)));
        let extended = webp_file(b"VP8X", b"\0\0\0\0\0\0\0\0\x1f\x03\0\x57\x02\0");
        assert_eq!(webp(&extended), Some((800, 600)));
    }
}
