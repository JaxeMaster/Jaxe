//! What is new in a release: `Get-ReleaseNotes`. The text comes from the internet, so the window shows it as text, with
//! a little formatting of its own (src/areas/updates/markdown.ts).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::Serialize;

use super::releases::Release;

/// Notes that came with the install.
const FILES: [&str; 7] = [
    "RELEASE.md",
    "RELEASE_NOTES.md",
    "release-notes.md",
    "release-notes.txt",
    "RELEASE.txt",
    "CHANGELOG.md",
    "changelog.txt",
];
/// Many times the longest there are.
const LONGEST: usize = 60_000;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Notes {
    pub title: String,
    pub day: Option<String>,
    /// Markdown, which may be empty.
    pub text: String,
}

/// Lines of plain text: no control characters, nothing that turns the direction of the text around, not too long.
fn tidy(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let shown = |c: &char| {
        let turns = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        matches!(c, '\n' | '\t') || !c.is_control() && !turns
    };
    let text: String = text.chars().filter(shown).take(LONGEST).collect();
    text.trim().to_owned()
}

pub fn of(release: &Release) -> Notes {
    let tag = &release.tag_name;
    let title = match release.name.trim() {
        "" => tag.clone(),
        name if name == tag => tag.clone(),
        name => format!("{}  ({tag})", tidy(name)),
    };
    Notes {
        title,
        day: release.day(),
        text: tidy(&release.body),
    }
}

/// The first file with notes beside the launcher, which comes before those of the project's page.
pub fn local(root: &Path) -> Option<Notes> {
    FILES.iter().find_map(|name| {
        let mut bytes = vec![];
        let file = File::open(root.join(name)).ok()?;
        // Four bytes are the most a character has.
        file.take(4 * LONGEST as u64).read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = tidy(text.trim_start_matches('\u{feff}'));
        (!text.is_empty()).then(|| Notes {
            title: (*name).to_owned(),
            day: None,
            text,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn notes_from_the_internet_have_no_tricks_and_an_end() {
        let release = |name: &str, body: &str| {
            let release = serde_json::json!({ "tag_name": "v1.0", "name": name, "body": body });
            of(&serde_json::from_value(release).unwrap())
        };
        let notes = release("one\u{202e}two", "a\r\nb\0\u{1b}[2J\tc\u{2066}\u{feff}\n\n");
        assert_eq!(notes.title, "onetwo  (v1.0)");
        assert_eq!(notes.text, "a\nb[2J\tc\u{feff}");
        assert_eq!(notes.day, None);
        assert_eq!(release(" v1.0 ", " \n").title, "v1.0");
        assert_eq!(
            release("", &"é".repeat(1 << 20)).text.chars().count(),
            LONGEST
        );
    }

    #[test]
    fn the_first_file_with_text_beside_the_launcher_is_shown() {
        let test = testing::ctx("notes");
        let root = &test.ctx.install.root;
        assert_eq!(local(root), None);
        test.file("jaxe/RELEASE.md", " \r\n");
        test.file("jaxe/changelog.txt", "later");
        test.file("jaxe/RELEASE.txt", b"\xEF\xBB\xBF# One\r\n\xFFtwo");
        let notes = local(root).unwrap();
        assert_eq!(
            (&*notes.title, &*notes.text),
            ("RELEASE.txt", "# One\n\u{fffd}two")
        );
        test.file("jaxe/RELEASE.txt", "x".repeat(5 * LONGEST));
        assert_eq!(local(root).unwrap().text.len(), LONGEST);
    }
}
