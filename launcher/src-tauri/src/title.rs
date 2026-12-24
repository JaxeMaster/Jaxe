//! The game in a folder: its program and title ID come from the folder's own `MicrosoftGame.Config`, so nothing about
//! the title is written here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::install::Install;
use crate::settings::Settings;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title {
    /// `$GameExeName`.
    pub exe: String,
    /// `$TitleId`, in upper case. Can be empty.
    pub id: String,
}

/// `Read-TitleInfo`.
pub fn read(dir: &Path) -> Option<Title> {
    static PATTERNS: OnceLock<[Regex; 2]> = OnceLock::new();
    let [exe, id] = PATTERNS.get_or_init(|| {
        let pattern = |text| Regex::new(text).expect("a valid pattern");
        [
            pattern(r#"<Executable\s+Name="([^"]+)""#),
            pattern(r"<TitleId>\s*([0-9A-Fa-f]+)\s*</TitleId>"),
        ]
    });
    let bytes = fs::read(dir.join("MicrosoftGame.Config")).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let find = |pattern: &Regex| pattern.captures(&text).map(|c| c[1].to_owned());
    let exe = find(exe)?;
    let id = find(id).unwrap_or_default().to_uppercase();
    Some(Title { exe, id })
}

/// The game's folder and title: the saved folder, or without one the folder around the install or the install itself,
/// where `Load-Settings` looks too.
pub fn current(install: &Install, settings: &Settings) -> Option<(PathBuf, Title)> {
    let saved = settings.get("GameDir");
    if !saved.is_empty() {
        let dir = PathBuf::from(saved);
        return read(&dir).map(|title| (dir, title));
    }
    let around = install.root.parent().map(Path::to_owned);
    around
        .into_iter()
        .chain([install.root.clone()])
        .find_map(|dir| read(&dir).map(|title| (dir, title)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn the_title_comes_from_the_folder_with_the_game() {
        let test = testing::ctx("title");
        assert_eq!(current(&test.install, &test.settings()), None);
        let config =
            r#"<Game><TitleId> 7a3b </TitleId><Executable Name="Game.exe" Id="G"/></Game>"#;
        test.file("MicrosoftGame.Config", config);
        let (dir, title) = current(&test.install, &test.settings()).unwrap();
        assert_eq!(
            (dir.as_path(), title.exe.as_str(), title.id.as_str()),
            (test.dir(), "Game.exe", "7A3B")
        );
        // A saved folder without the game is not replaced by a guess.
        test.change(&[("GameDir", "/nowhere")]).unwrap();
        assert_eq!(current(&test.install, &test.settings()), None);
    }
}
