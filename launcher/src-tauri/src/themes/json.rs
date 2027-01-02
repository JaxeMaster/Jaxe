//! JSON as people write it by hand: with comments and with a comma after the last entry, like VS Code's own settings.

use std::ops::Range;

use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

/// Entries of one file. A theme has a hundred; a few million would take up the memory.
const MOST: usize = 50_000;

/// What a text holds.
#[derive(Debug, PartialEq)]
pub struct Read {
    pub value: Value,
    /// Where the value of `name` is in the text, quotes included.
    pub name: Option<Range<usize>>,
    /// There are comments, which writing the file again would lose.
    pub comments: bool,
}

/// Where a text stops being JSON, as an editor counts: both from 1, the column in characters.
#[derive(Debug, PartialEq, Eq)]
pub struct Wrong {
    pub line: usize,
    pub column: usize,
    /// The parser's own words, in English.
    pub why: String,
}

pub fn read(text: &str) -> Result<Read, Wrong> {
    let (plain, comments, commas) = plain(text);
    if commas > MOST {
        return Err(Wrong {
            line: 1,
            column: 1,
            why: "too many entries".to_owned(),
        });
    }
    // The parser gives up on more than 128 levels, so a deeply nested file cannot use up the stack.
    let value = serde_json::from_slice(&plain).map_err(|error| {
        let why = error.to_string();
        let (line, column) = (error.line().max(1), error.column());
        let start = text.split('\n').nth(line - 1).unwrap_or_default();
        let before = &start.as_bytes()[..column.saturating_sub(1).min(start.len())];
        Wrong {
            line,
            column: String::from_utf8_lossy(before).chars().count() + 1,
            why: why.split(" at line ").next().unwrap_or(&why).to_owned(),
        }
    })?;
    let name = name(&plain);
    Ok(Read {
        value,
        name,
        comments,
    })
}

fn name(plain: &[u8]) -> Option<Range<usize>> {
    #[derive(Deserialize)]
    struct Head<'a> {
        #[serde(borrow)]
        name: &'a RawValue,
    }
    let name = serde_json::from_slice::<Head>(plain).ok()?.name.get();
    // It is a part of `plain`, which has everything where the text has it.
    let start = name.as_ptr() as usize - plain.as_ptr() as usize;
    Some(start..start + name.len())
}

/// The same bytes in the same places, with spaces for the comments and the commas nothing follows. Also whether there
/// are comments, and how many commas.
fn plain(text: &str) -> (Vec<u8>, bool, usize) {
    let mut out = text.as_bytes().to_vec();
    let (mut comments, mut commas) = (false, 0);
    // The last byte that means something, and where a comma is that may turn out to be the last.
    let mut last = 0;
    let mut comma = None;
    let mut at = 0;
    while at < out.len() {
        match (out[at], out.get(at + 1)) {
            (b'"', _) => {
                at += 1;
                while at < out.len() && out[at] != b'"' && out[at] != b'\n' {
                    at += if out[at] == b'\\' { 2 } else { 1 };
                }
                last = b'"';
                comma = None;
            }
            (b'/', Some(b'/')) => {
                comments = true;
                while at < out.len() && out[at] != b'\n' {
                    out[at] = b' ';
                    at += 1;
                }
                continue;
            }
            (b'/', Some(b'*')) => {
                let end = text[at + 2..].find("*/").map(|n| at + n + 4);
                // One that never ends stays, for the parser to complain about.
                let Some(end) = end else { break };
                comments = true;
                for byte in &mut out[at..end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                at = end;
                continue;
            }
            (b',', _) => {
                commas += 1;
                comma = (!matches!(last, 0 | b'{' | b'[' | b',' | b':')).then_some(at);
                last = b',';
            }
            (end @ (b'}' | b']'), _) => {
                if let Some(comma) = comma.take() {
                    out[comma] = b' ';
                }
                last = end;
            }
            (byte, _) if !byte.is_ascii_whitespace() => {
                last = byte;
                comma = None;
            }
            _ => {}
        }
        at += 1;
    }
    (out, comments, commas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comments_and_last_commas_are_allowed_but_not_inside_texts() {
        let text = "// a theme\n{ /* by\nme */ \"a\": \"// no, \\\" /* no */\", // yes\n \"b\": [1, 2, /**/ ], }\n";
        let read = read(text).unwrap();
        assert_eq!(
            read.value,
            json!({ "a": "// no, \" /* no */", "b": [1, 2] })
        );
        assert!(read.comments);
        assert!(!super::read(r#"{ "a": "https://x" }"#).unwrap().comments);
    }

    #[test]
    fn an_error_names_the_place_an_editor_shows() {
        let at = |text: &str| {
            let wrong = read(text).unwrap_err();
            (wrong.line, wrong.column, wrong.why)
        };
        assert_eq!(
            at("{\n  \"a\": 1\n  \"b\": 2\n}"),
            (3, 3, "expected `,` or `}`".to_owned())
        );
        // Characters and not bytes, and a comment before it does not move the place.
        assert_eq!(at("/* für\n */ { \"ä\": \"ü\", x }").0, 2);
        assert_eq!(at("{ \"ä\": \"ü\", x }").1, 13);
        for text in [
            "",
            "{",
            "{ \"a\": /* never ends",
            "{,}",
            "[1,,]",
            "\"\\",
            "{ \"a\": \"\n\" }",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn the_place_of_the_name_is_that_in_the_text() {
        let text = "/* ü \"name\": 1 */ { \"a\": { \"name\": 2 }, \"name\": \"x\\\"y\", }";
        assert_eq!(&text[read(text).unwrap().name.unwrap()], "\"x\\\"y\"");
        for text in ["{}", "[]", "{ \"name\": 1, \"name\": 2 }"] {
            assert_eq!(read(text).unwrap().name, None);
        }
    }

    #[test]
    fn a_file_with_millions_of_entries_is_not_read() {
        let text = format!("[{}1]", "1,".repeat(MOST + 1));
        assert_eq!(read(&text).unwrap_err().why, "too many entries");
        assert!(read(&format!("[\"{}\"]", ",".repeat(MOST + 1))).is_ok());
    }

    #[test]
    fn a_deeply_nested_file_is_an_error_and_not_a_crash() {
        for text in ["[".repeat(500_000), "{\"a\":".repeat(200_000)] {
            assert!(read(&text).unwrap_err().why.contains("recursion"));
        }
    }
}
