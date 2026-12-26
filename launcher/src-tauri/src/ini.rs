//! The text of `jaxe.ini`: one `Key=value` per line, UTF-8 with a byte-order mark and CRLF line ends, as Windows
//! PowerShell's `Set-Content -Encoding UTF8` in `Save-Settings` writes it.
//!
//! The document keeps every line in its place. The PowerShell launcher drops what it does not know when it saves; this
//! one shares the file with older and newer versions, so unknown keys, comments and the order stay.

const BOM: &str = "\u{feff}";

/// The file's lines, without their line ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    lines: Vec<String>,
}

/// `Load-Settings` reads lines that match `^(\w+)=(.*)$`. Anything else is kept but means nothing.
fn entry(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    (!key.is_empty() && key.chars().all(word)).then_some((key, value))
}

impl Document {
    pub fn decode(bytes: &[u8]) -> Self {
        Self::parse(&decode_text(bytes))
    }

    /// Splits at CRLF, LF and CR, as `Get-Content` does.
    pub fn parse(text: &str) -> Self {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        // The end of the last line is not another line.
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        Self { lines }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut text = String::from(BOM);
        for line in &self.lines {
            text.push_str(line);
            text.push_str("\r\n");
        }
        text.into_bytes()
    }

    /// The lines that mean something, in their order: a key can be there more than once.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|line| entry(line))
    }

    /// A key's value. PowerShell compares keys without case, and the last line with a key counts.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines
            .iter()
            .rev()
            .filter_map(|line| entry(line))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    }

    /// Writes a value into the line that counts for the key, or into a new last line. A line break would make a
    /// second line of the value, so it becomes a space.
    pub fn set(&mut self, key: &str, value: &str) {
        let value = value.replace(['\r', '\n'], " ");
        let line = self
            .lines
            .iter_mut()
            .rev()
            .find(|line| entry(line).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)));
        match line {
            Some(line) => {
                let end = line.find('=').unwrap_or(line.len());
                line.truncate(end);
                line.push('=');
                line.push_str(&value);
            }
            None => self.lines.push(format!("{key}={value}")),
        }
    }
}

/// UTF-8 or UTF-16 with a byte-order mark. Without one Windows PowerShell reads the system's ANSI code page, which an
/// editor may have saved: that is used for anything that is not valid UTF-8.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| unit(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => ansi(bytes),
        },
    }
}

#[cfg(windows)]
fn ansi(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let Ok(length) = i32::try_from(bytes.len()) else {
        return String::from_utf8_lossy(bytes).into_owned();
    };
    // A code page never makes more UTF-16 units than it has bytes.
    let mut wide = vec![0u16; bytes.len()];
    // SAFETY: both buffers are valid for the lengths passed with them.
    let written = unsafe {
        MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), length, wide.as_mut_ptr(), length)
    };
    match usize::try_from(written) {
        Ok(n) if n > 0 => String::from_utf16_lossy(&wide[..n]),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(not(windows))]
fn ansi(bytes: &[u8]) -> String {
    windows_1252(bytes)
}

/// Western European Windows, for the systems without code pages this is tested on.
#[cfg(any(not(windows), test))]
fn windows_1252(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&b| {
            if (0x80..0xa0).contains(&b) {
                HIGH[usize::from(b) - 0x80]
            } else {
                b.into()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_without_changes_gives_the_same_bytes() {
        let bytes = "\u{feff}Theme=Red\r\nExtra=\r\nNewer=1\r\n".as_bytes();
        assert_eq!(Document::decode(bytes).encode(), bytes);
    }

    #[test]
    fn unknown_lines_keep_their_place_and_text() {
        let mut doc = Document::parse("; my notes\r\n\r\nFuture Key = x\nTheme=Red\rNewer=a=b\n");
        doc.set("Theme", "Slate");
        doc.set("Overlay", "On");
        assert_eq!(
            String::from_utf8(doc.encode()).unwrap(),
            "\u{feff}; my notes\r\n\r\nFuture Key = x\r\nTheme=Slate\r\nNewer=a=b\r\nOverlay=On\r\n"
        );
    }

    #[test]
    fn keys_match_without_case_and_the_last_line_counts() {
        let mut doc = Document::parse("theme=Gold\nTHEME=Synth\n");
        assert_eq!(doc.get("Theme"), Some("Synth"));
        doc.set("Theme", "Red");
        assert_eq!(doc, Document::parse("theme=Gold\nTHEME=Red\n"));
    }

    #[test]
    fn values_keep_equals_signs_and_spaces_but_no_line_breaks() {
        let mut doc = Document::parse("Extra=JAXE_A=1;JAXE_B=2 \n");
        assert_eq!(doc.get("Extra"), Some("JAXE_A=1;JAXE_B=2 "));
        doc.set("Extra", "JAXE_A=1\r\nTesterKey=x");
        assert_eq!(doc.get("Extra"), Some("JAXE_A=1  TesterKey=x"));
        assert_eq!(doc.get("TesterKey"), None);
    }

    #[test]
    fn an_empty_file_has_no_lines() {
        assert_eq!(Document::decode(b""), Document::default());
        assert_eq!(Document::decode(BOM.as_bytes()), Document::default());
    }

    #[test]
    fn text_is_read_in_every_encoding_an_editor_leaves() {
        let want = Document::parse("Language=Español\n");
        let utf16 = |le: bool| -> Vec<u8> {
            "\u{feff}Language=Español\r\n"
                .encode_utf16()
                .flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() })
                .collect()
        };
        assert_eq!(
            Document::decode("\u{feff}Language=Español\r\n".as_bytes()),
            want
        );
        assert_eq!(Document::decode("Language=Español\r\n".as_bytes()), want);
        assert_eq!(Document::decode(&utf16(true)), want);
        assert_eq!(Document::decode(&utf16(false)), want);
        assert_eq!(
            Document::parse(&windows_1252(b"Language=Espa\xf1ol\r\n")),
            want
        );
        #[cfg(not(windows))]
        assert_eq!(Document::decode(b"Language=Espa\xf1ol\r\n"), want);
    }
}
