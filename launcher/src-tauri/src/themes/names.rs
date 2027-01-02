//! File names for themes: made from what the player calls them, and safe on Windows.

use crate::files::entry_path;

/// Characters of a name before a number.
const LONGEST: usize = 50;

/// The name of a new file without `.json`, one that is not `taken`. Letters of all languages stay; the rest becomes a
/// hyphen.
pub fn id_for(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let letter = |c: char| if c.is_alphanumeric() { c } else { '-' };
    let plain: String = name.to_lowercase().chars().map(letter).collect();
    let words: Vec<_> = plain.split('-').filter(|word| !word.is_empty()).collect();
    let id: String = words.join("-").chars().take(LONGEST).collect();
    let id = match id.trim_end_matches('-') {
        "" => "theme".to_owned(),
        // `con.json` is the console to Windows.
        id if entry_path(&format!("{id}.json")).is_none() => format!("theme-{id}"),
        id => id.to_owned(),
    };
    let numbered = (2..).map(|n| format!("{id}-{n}"));
    std::iter::once(id.clone())
        .chain(numbered)
        .find(|id| !taken(id))
        .unwrap_or(id)
}

/// Whether Windows takes two names for the same file.
pub fn is_same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase() || a.to_uppercase() == b.to_uppercase()
}

/// A name for a copy: the same with the next number that is free.
pub fn copy_of(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let stem = match name.rsplit_once(' ') {
        Some((stem, number)) if number.parse::<u32>().is_ok() => stem,
        _ => name,
    };
    (2..)
        .map(|n| format!("{stem} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_is_safe_on_windows_whatever_the_theme_is_called() {
        let free = |name: &str| id_for(name, |_| false);
        for (name, id) in [
            ("Neon Harbour", "neon-harbour"),
            ("  ..\\..//C:\\evil?.json ", "c-evil-json"),
            ("夜の港 2", "夜の港-2"),
            ("ÄÖÜ!", "äöü"),
            ("CON", "theme-con"),
            ("com1", "theme-com1"),
            ("LPT¹", "theme-lpt¹"),
            ("conin$", "conin"),
            ("...", "theme"),
            ("", "theme"),
            ("\u{202e}\u{0}", "theme"),
        ] {
            assert_eq!(free(name), id);
            assert!(entry_path(&format!("{id}.json")).is_some());
        }
        let long = free(&"ab ".repeat(100));
        assert!(long.len() <= LONGEST && !long.ends_with('-'));
        assert!(free(&"\u{10400}".repeat(100)).len() < 250);
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let there = ["Neon", "NEON-2"];
        let taken = |id: &str| there.iter().any(|name| is_same(name, id));
        assert_eq!(id_for("neon", taken), "neon-3");
        let names = ["Neon", "Neon 2"];
        assert_eq!(copy_of("Neon", |n| names.contains(&n)), "Neon 3");
        assert_eq!(copy_of("Neon 2", |n| names.contains(&n)), "Neon 3");
    }
}
