use std::io::Write;
use std::path::{Path, PathBuf};

use jaxe_gui::Theme;
use serde::{Deserialize, Serialize};

use crate::run::failure::{At, Failure};

/// The themes in the order System lists them, under the names the file keeps.
const THEMES: [(&str, Theme); 7] = [
    ("red", Theme::Red),
    ("purple", Theme::Purple),
    ("midnight", Theme::Midnight),
    ("santos", Theme::Santos),
    ("gold", Theme::Gold),
    ("synth", Theme::Synth),
    ("slate", Theme::Slate),
];

/// Each theme's accent and page colours in `kit.slint`, for the panels in the game.
const COLOURS: [([u8; 3], [u8; 3]); THEMES.len()] = [
    ([0xe5, 0x48, 0x4d], [0x11, 0x11, 0x12]),
    ([0xb6, 0x9c, 0xf5], [0x12, 0x10, 0x15]),
    ([0x5b, 0x9d, 0xf5], [0x0e, 0x11, 0x17]),
    ([0x3d, 0xbe, 0x8b], [0x0f, 0x13, 0x11]),
    ([0xd9, 0xa8, 0x4e], [0x13, 0x12, 0x0f]),
    ([0xe2, 0x6b, 0xb0], [0x13, 0x10, 0x18]),
    ([0xc8, 0xcd, 0xd5], [0x12, 0x13, 0x14]),
];

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default = "yes")]
    notify_updates: bool,
    #[serde(default)]
    theme: String,
    #[serde(default)]
    profile: Option<String>,
    /// The card Play last ran on, as `vendor:device` in hex.
    #[serde(default)]
    gpu: Option<String>,
    /// The graphics card warning last dismissed: a different one shows again.
    #[serde(default)]
    card_dismissed: Option<String>,
}

impl Default for Stored {
    fn default() -> Self {
        Self {
            notify_updates: true,
            theme: String::new(),
            profile: None,
            gpu: None,
            card_dismissed: None,
        }
    }
}

fn yes() -> bool {
    true
}

pub fn file() -> PathBuf {
    jaxe_core::paths::config_home().join("gui.json")
}

/// The launcher's own choices, kept apart from config.toml: update notices and the theme.
pub struct Preferences {
    file: PathBuf,
    stored: Stored,
}

impl Preferences {
    pub fn load() -> Result<Self, Failure> {
        Self::load_from(file())
    }

    /// The defaults, saved to `file` on the first change.
    pub fn fresh(file: PathBuf) -> Self {
        Self {
            file,
            stored: Stored::default(),
        }
    }

    fn load_from(file: PathBuf) -> Result<Self, Failure> {
        let stored = read(&file)?;
        Ok(Self { file, stored })
    }

    pub fn profile(&self) -> Option<String> {
        self.stored.profile.clone()
    }

    pub fn set_profile(&mut self, profile: Option<String>) -> Result<(), Failure> {
        self.update(|stored| stored.profile = profile)
    }

    pub fn gpu(&self) -> Option<String> {
        self.stored.gpu.clone()
    }

    pub fn set_gpu(&mut self, gpu: String) -> Result<(), Failure> {
        self.update(|stored| stored.gpu = Some(gpu))
    }

    pub fn card_dismissed(&self) -> Option<&str> {
        self.stored.card_dismissed.as_deref()
    }

    pub fn dismiss_card(&mut self, warning: &str) -> Result<(), Failure> {
        self.update(|stored| stored.card_dismissed = Some(warning.to_owned()))
    }

    pub fn notify_updates(&self) -> bool {
        self.stored.notify_updates
    }

    pub fn theme(&self) -> Theme {
        THEMES[self.theme_index()].1
    }

    /// The theme's place in [`THEMES`]; a name this version has no theme for is Red.
    pub fn theme_index(&self) -> usize {
        THEMES.iter().position(|(name, _)| *name == self.stored.theme).unwrap_or(0)
    }

    /// The theme's accent and page colours.
    pub fn colours(&self) -> ([u8; 3], [u8; 3]) {
        COLOURS[self.theme_index()]
    }

    pub fn set_notify_updates(&mut self, enabled: bool) -> Result<(), Failure> {
        self.update(|stored| stored.notify_updates = enabled)
    }

    pub fn set_theme(&mut self, index: usize) -> Result<(), Failure> {
        let (name, _) = THEMES[index.min(THEMES.len() - 1)];
        self.update(|stored| stored.theme = name.to_owned())
    }

    /// One change, made to what the file holds now rather than to what this window read before, so a change from
    /// another launcher window is kept. Windows take turns through a lock beside the file. This window takes the
    /// result only once it is written: a change that fails leaves nothing behind for a later save to write.
    fn update(&mut self, change: impl FnOnce(&mut Stored)) -> Result<(), Failure> {
        let folder = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder).at(folder.display())?;
        let lock_file = self.file.with_extension("json.lock");
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_file)
            .at(lock_file.display())?;
        lock.lock().at(lock_file.display())?;
        let mut stored = read(&self.file)?;
        change(&mut stored);
        let mut temporary = tempfile::NamedTempFile::new_in(folder).at(folder.display())?;
        let text = serde_json::to_string_pretty(&stored).unwrap_or_default();
        writeln!(temporary, "{text}").at(self.file.display())?;
        temporary
            .persist(&self.file)
            .map_err(|error| error.error)
            .at(self.file.display())?;
        self.stored = stored;
        Ok(())
    }
}

/// What the file holds, or the defaults when there is no file yet.
fn read(file: &Path) -> Result<Stored, Failure> {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str::<Stored>(&text).map_err(|error| Failure::Config(format!("{}: {error}", file.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Stored::default()),
        Err(error) => Err(error).at(file.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panels_in_the_game_take_the_launchers_colours() {
        let kit = include_str!("../../../../crates/jaxe-gui/ui/kit.slint");
        for ((name, _), (accent, page)) in THEMES.iter().zip(COLOURS) {
            let line = kit.lines().find(|line| line.contains(&format!("<InkColours> {name}:"))).expect(name);
            let hex = |[r, g, b]: [u8; 3]| format!("#{r:02x}{g:02x}{b:02x}");
            assert!(line.contains(&format!(" accent: {},", hex(accent))), "{name}");
            assert!(line.contains(&format!(" page: {},", hex(page))), "{name}");
        }
    }

    #[test]
    fn a_theme_is_kept_and_an_unknown_one_is_red() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gui.json");

        let mut preferences = Preferences::load_from(file.clone()).unwrap();
        assert_eq!(preferences.theme(), Theme::Red, "no file");
        preferences.set_notify_updates(false).unwrap();
        preferences.set_theme(2).unwrap();
        let reloaded = Preferences::load_from(file.clone()).unwrap();
        assert_eq!(reloaded.theme(), Theme::Midnight);
        assert!(
            !reloaded.notify_updates(),
            "saving the theme keeps the notice choice"
        );

        std::fs::write(&file, r#"{"notify_updates": false, "theme": "light"}"#).unwrap();
        let unknown = Preferences::load_from(file).unwrap();
        assert_eq!(unknown.theme(), Theme::Red, "a theme an older version had");
        assert!(!unknown.notify_updates());
    }

    #[test]
    fn a_change_that_fails_to_save_is_not_saved_by_a_later_one() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gui.json");
        let mut preferences = Preferences::load_from(file.clone()).unwrap();
        preferences.set_theme(2).unwrap();

        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let refused = preferences.set_notify_updates(false);
        std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(refused.is_err(), "the folder takes no new file");
        assert!(preferences.notify_updates(), "the window keeps what is saved");

        preferences.set_theme(6).unwrap();
        let reloaded = Preferences::load_from(file).unwrap();
        assert_eq!(reloaded.theme(), Theme::Slate);
        assert!(reloaded.notify_updates(), "the refused change stays unsaved");
    }

    #[test]
    fn two_windows_keep_each_others_changes() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gui.json");
        let mut first = Preferences::load_from(file.clone()).unwrap();
        let mut second = Preferences::load_from(file.clone()).unwrap();

        first.set_notify_updates(false).unwrap();
        second.set_theme(6).unwrap();

        let reloaded = Preferences::load_from(file).unwrap();
        assert!(!reloaded.notify_updates(), "the second window kept the first one's change");
        assert_eq!(reloaded.theme(), Theme::Slate);
        assert!(!second.notify_updates(), "the second window took what the file held");
    }

    #[test]
    fn card_dismissal_keeps_the_warning_dismissed_and_persists() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("gui.json");
        std::fs::write(&file, r#"{"theme": "slate"}"#).unwrap();

        let mut preferences = Preferences::load_from(file.clone()).unwrap();
        assert_eq!(preferences.card_dismissed(), None, "absent field: nothing dismissed");

        preferences.dismiss_card("Resizable BAR is off").unwrap();
        preferences.dismiss_card("The card runs on PCIe x8 of x16").unwrap();

        let reloaded = Preferences::load_from(file).unwrap();
        assert_eq!(reloaded.card_dismissed(), Some("The card runs on PCIe x8 of x16"), "the last one dismissed replaces the first");
        assert_eq!(reloaded.theme(), Theme::Slate, "dismissing the card warning keeps other preferences");
    }
}
