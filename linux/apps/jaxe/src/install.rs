//! The application menu entry, for the program that is running.

use std::path::{Path, PathBuf};

use jaxe_core::paths;

use crate::run::failure::{At, Failure};

pub mod steam;

const ENTRY: &str = "applications/jaxe.desktop";
const TITLE_ENTRY: &str = "applications/jaxe-title.desktop";
const ICONS: [(&str, &[u8]); 4] = [
    ("icons/hicolor/256x256/apps/jaxe.png", jaxe_gui::ICON),
    ("icons/hicolor/512x512/apps/jaxe.png", jaxe_gui::ICON_LARGE),
    ("icons/hicolor/256x256/apps/jaxe-title.png", jaxe_gui::TITLE_ICON),
    ("icons/hicolor/512x512/apps/jaxe-title.png", jaxe_gui::TITLE_ICON_LARGE),
];

fn desktop_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
        .unwrap_or_else(|| paths::home().join(".local/share"))
}

fn quoted(path: &Path) -> Result<String, Failure> {
    let refused = |why: &str| Failure::Config(format!("{}: {why}, which an application shortcut cannot name", path.display()));
    let text = path.to_str().ok_or_else(|| refused("not UTF-8"))?;
    if text.chars().any(char::is_control) {
        return Err(refused("control characters"));
    }
    let escaped = text
        .replace('%', "%%")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    Ok(format!("\"{escaped}\""))
}

/// The distrobox this process runs in. The menu entries start Jaxe in it again, so that updates
/// and setup keep the box's compilers and libraries, which the host may not have.
struct Distrobox {
    enter: String,
    name: String,
}

impl Distrobox {
    fn current() -> Option<Self> {
        let name = std::env::var("CONTAINER_ID").ok().filter(|name| !name.is_empty())?;
        if !crate::setup::tool::in_container() {
            return None;
        }
        // A rootful box is entered through sudo, which a menu entry cannot answer.
        let containerenv = std::fs::read_to_string("/run/.containerenv").unwrap_or_default();
        if containerenv.lines().any(|line| line == "rootless=0") {
            return None;
        }
        let enter = std::env::var("DISTROBOX_PATH")
            .ok()
            .filter(|path| path.starts_with('/'))
            .unwrap_or_else(|| "distrobox".to_owned());
        Some(Self { enter, name })
    }
}

pub fn from_host(command: &str) -> String {
    match Distrobox::current() {
        Some(distrobox) if container_name(&distrobox.name) => {
            format!("distrobox enter -n {} -- {command}", distrobox.name)
        }
        _ => command.to_owned(),
    }
}

fn container_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// The start of an entry's `Exec` line: the executable, entered through the distrobox when there is one.
fn launch(exe: &Path, distrobox: Option<&Distrobox>) -> Result<String, Failure> {
    let exe = quoted(exe)?;
    Ok(match distrobox {
        Some(distrobox) => format!(
            "{} enter -n {} -- {exe}",
            quoted(Path::new(&distrobox.enter))?,
            quoted(Path::new(&distrobox.name))?
        ),
        None => exe,
    })
}

fn shortcut(exe: &Path) -> Result<(), Failure> {
    let home = desktop_home();
    for (path, bytes) in ICONS {
        let icon = home.join(path);
        if let Some(folder) = icon.parent() {
            std::fs::create_dir_all(folder).at(folder.display())?;
        }
        std::fs::write(&icon, bytes).at(icon.display())?;
    }
    let (entry, title_entry) = (home.join(ENTRY), home.join(TITLE_ENTRY));
    if let Some(folder) = entry.parent() {
        std::fs::create_dir_all(folder).at(folder.display())?;
    }
    let exe = launch(exe, Distrobox::current().as_ref())?;
    // Let desktops resolve the running title without adding a second menu item.
    let title = format!(
        "[Desktop Entry]\nType=Application\nName=Jaxe Title\nExec={exe} run\nIcon=jaxe-title\nNoDisplay=true\nStartupWMClass=jaxe-title\nTerminal=false\n"
    );
    std::fs::write(&title_entry, title).at(title_entry.display())?;
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=Jaxe Launcher\nComment=Set up and run the game\nExec={exe} gui\nIcon=jaxe\nCategories=Game;\nStartupWMClass=jaxe\nTerminal=false\n"
    );
    std::fs::write(&entry, text).at(entry.display())
}

/// Whether the application menu entry is there (Remove shortcut takes it out; Add shortcut puts it back).
pub fn has_shortcut() -> bool {
    desktop_home().join(ENTRY).is_file()
}

/// Puts the application menu entry in, for this program where it is now.
pub fn add_shortcut() -> Result<(), Failure> {
    shortcut(&std::env::current_exe().at("this program's own file")?)
}

pub fn remove_shortcut() -> Result<(), Failure> {
    let home = desktop_home();
    for path in [ENTRY, TITLE_ENTRY].into_iter().chain(ICONS.map(|(path, _)| path)) {
        let file = home.join(path);
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error).at(file.display()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_entries_made_in_a_distrobox_enter_it_again() {
        let exe = Path::new("/home/me/Games/jaxe/jaxe");
        let distrobox = Distrobox {
            enter: "/usr/bin/distrobox".to_owned(),
            name: "fedora".to_owned(),
        };
        let cases = [
            ("host", None, r#""/home/me/Games/jaxe/jaxe""#),
            (
                "distrobox",
                Some(&distrobox),
                r#""/usr/bin/distrobox" enter -n "fedora" -- "/home/me/Games/jaxe/jaxe""#,
            ),
        ];
        for (name, distrobox, expected) in cases {
            assert_eq!(launch(exe, distrobox).unwrap(), expected, "{name}");
        }
    }
}
