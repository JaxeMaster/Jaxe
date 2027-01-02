//! `%LOCALAPPDATA%\jaxe\themes`: one file for each theme, and which of them is on. The folder is shared by every
//! install, and neither launcher's updates touch it.

use std::collections::BTreeMap;
use std::fs::{self, File, Metadata, TryLockError};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::content::{self, Theme};
use super::json;
use super::names::{id_for, is_same};
use crate::files::{patiently, write_new, write_whole};
use crate::install::Install;
use crate::text;
use crate::text::Text;

/// Bytes of a theme's file: room for the largest picture.
pub const LARGEST: usize = 12 << 20;
/// Themes that are looked at.
const MOST: usize = 200;
/// How long another launcher may take for its change.
const PATIENCE: Duration = Duration::from_secs(3);
/// Names that no theme gets, as they begin with a dot.
const ACTIVE: &str = ".active.json";
const LOOK: &str = ".look";
const LOCK: &str = ".lock";

#[derive(Clone)]
pub struct Folder {
    path: PathBuf,
    /// The install whose theme is on: its folder.
    install: String,
}

/// Tells a changed file from the one before, without reading it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    changed: Option<SystemTime>,
    size: u64,
}

impl Stamp {
    fn of(meta: &Metadata) -> Self {
        Self {
            changed: meta.modified().ok(),
            size: meta.len(),
        }
    }

    pub fn is_younger(&self, age: Duration) -> bool {
        let old = self.changed.and_then(|changed| changed.elapsed().ok());
        old.is_some_and(|old| old < age)
    }
}

/// A file of the folder. The window only knows its `id`, and it is only ever found by comparing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// The file's name without `.json`.
    pub id: String,
    pub path: PathBuf,
    pub stamp: Stamp,
}

/// How the launcher looks with a built-in theme. Not in `jaxe.ini`: `jaxe.ps1` drops what it does not know when it saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Redline,
    /// As the launcher was before, and as `jaxe.ps1` is.
    Legacy,
}

/// The theme that is on in an install.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub id: String,
    /// The value of `Theme` that goes with it. With another one there somebody picked another theme.
    pub base: String,
    /// `Theme::risk` of what the player confirmed.
    pub kept: String,
    /// When, in milliseconds: tells two choices of the same theme apart.
    pub at: u64,
}

/// A theme's file that could be read.
#[derive(Debug)]
pub struct ThemeFile {
    pub text: String,
    pub json: json::Read,
    pub theme: Theme,
}

impl Folder {
    pub fn of(install: &Install) -> Self {
        Self {
            path: install.shared().join("themes"),
            install: install.root.to_string_lossy().into_owned(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The themes in the order of their names.
    pub fn list(&self) -> Vec<Found> {
        let mut found = self.all();
        found.sort_by_key(|file| file.id.to_lowercase());
        found.truncate(MOST);
        found
    }

    fn all(&self) -> Vec<Found> {
        let entries = fs::read_dir(&self.path).into_iter().flatten().flatten();
        entries
            .filter_map(|entry| {
                let path = entry.path();
                let id = path.file_stem()?.to_str()?.to_owned();
                let is_json = path.extension()?.eq_ignore_ascii_case("json");
                if !is_json || id.starts_with('.') {
                    return None;
                }
                // Of a link itself, not of what it leads to. Neither a link nor a folder is a theme.
                let meta = entry.metadata().ok().filter(Metadata::is_file)?;
                let stamp = Stamp::of(&meta);
                Some(Found { id, path, stamp })
            })
            .collect()
    }

    pub fn find(&self, id: &str) -> Option<Found> {
        self.all().into_iter().find(|file| file.id == id)
    }

    /// Waits for the other launcher, and keeps it waiting until this is dropped.
    pub fn lock(&self) -> io::Result<File> {
        fs::create_dir_all(&self.path)?;
        let open = || {
            // Not `append`: Windows refuses to lock a file that is only open for that.
            File::options()
                .create(true)
                .write(true)
                .truncate(false)
                .open(self.path.join(LOCK))
        };
        let file = patiently(open)?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(error)) => return Err(error),
                Err(TryLockError::WouldBlock) if start.elapsed() > PATIENCE => {
                    return Err(ErrorKind::ResourceBusy.into());
                }
                Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(20)),
            }
        }
    }

    /// Writes a new file for a theme with this name and returns its id. Only while locked.
    pub fn add(&self, name: &str, content: &[u8]) -> io::Result<String> {
        let there = self.all();
        let mut refused: Vec<String> = vec![];
        loop {
            let id = id_for(name, |id| {
                there
                    .iter()
                    .map(|file| &file.id)
                    .chain(&refused)
                    .any(|own| is_same(own, id))
            });
            match write_new(&self.path.join(format!("{id}.json")), content) {
                // A folder or something else with that name.
                Err(e) if e.kind() == ErrorKind::AlreadyExists && refused.len() < 50 => {
                    refused.push(id);
                }
                result => return result.map(|()| id),
            }
        }
    }

    fn active(&self) -> BTreeMap<String, Marker> {
        // One that cannot be read is like none: the built-in theme is always there.
        let text = read_file(&self.path.join(ACTIVE), false, LARGEST);
        text.ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Tells whether another launcher turned a theme on or off, or picked a look.
    pub fn stamps(&self) -> [Option<Stamp>; 2] {
        [ACTIVE, LOOK].map(|name| {
            let meta = fs::symlink_metadata(self.path.join(name)).ok()?;
            Some(Stamp::of(&meta))
        })
    }

    /// The look of every install, Redline until the player picks one.
    pub fn look(&self) -> Look {
        let text = read_file(&self.path.join(LOOK), false, 100);
        text.ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn set_look(&self, look: Look) -> io::Result<()> {
        let _lock = self.lock()?;
        write_whole(&self.path.join(LOOK), &serde_json::to_vec(&look)?)
    }

    /// What is on in this install.
    pub fn marker(&self) -> Option<Marker> {
        self.active().remove(&self.install)
    }

    pub fn set_marker(&self, id: &str, base: &str, kept: &str) -> io::Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let marker = Marker {
            id: id.to_owned(),
            base: base.to_owned(),
            kept: kept.to_owned(),
            at: now.map_or(0, |time| time.as_millis() as u64),
        };
        self.change(|active| {
            active.insert(self.install.clone(), marker);
            true
        })
    }

    /// Forgets that this theme is on, unless another launcher turned one on meanwhile.
    pub fn forget(&self, marker: &Marker) -> io::Result<()> {
        self.change(|active| {
            let same = active.get(&self.install) == Some(marker);
            same && active.remove(&self.install).is_some()
        })
    }

    /// `act` says whether it changed anything.
    fn change(&self, act: impl FnOnce(&mut BTreeMap<String, Marker>) -> bool) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut active = self.active();
        if !act(&mut active) {
            return Ok(());
        }
        let text = serde_json::to_vec_pretty(&active)?;
        write_whole(&self.path.join(ACTIVE), &text)
    }
}

/// A whole file of at most `largest` bytes. `follow`: the player picked it in a dialog, so it may be a link.
pub fn read_file(path: &Path, follow: bool, largest: usize) -> Result<Vec<u8>, Text> {
    let failed = |error: io::Error| text!("app.fileError", &error);
    let meta = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    // Never opened when it is something else: a pipe would wait for its other end.
    if !meta
        .as_ref()
        .map_err(|e| text!("app.fileError", e))?
        .is_file()
    {
        return Err(text!("themes.noFile"));
    }
    let large = || text!("themes.large", &(largest >> 20));
    if meta.is_ok_and(|meta| meta.len() > largest as u64) {
        return Err(large());
    }
    let mut bytes = vec![];
    let file = patiently(|| File::open(path)).map_err(failed)?;
    file.take(largest as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > largest {
        return Err(large());
    }
    Ok(bytes)
}

/// A theme's file, or why nothing of it can be used. `stem` stands for a name that is missing.
pub fn read_theme(path: &Path, follow: bool, stem: &str) -> Result<ThemeFile, Text> {
    let bytes = read_file(path, follow, LARGEST)?;
    let text = String::from_utf8(bytes).map_err(|_| text!("themes.notUtf8"))?;
    let text = text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text);
    let json = json::read(&text)
        .map_err(|wrong| text!("themes.json", &wrong.line, &wrong.column, &wrong.why))?;
    let theme = content::check(&json.value, stem)?;
    Ok(ThemeFile { text, json, theme })
}

impl ThemeFile {
    /// The file with another name in it. The rest stays as it was written, with its comments.
    pub fn renamed(&self, name: &str) -> Vec<u8> {
        if let Some(place) = &self.json.name {
            let mut text = self.text.clone();
            text.replace_range(place.clone(), &Value::from(name).to_string());
            return text.into_bytes();
        }
        let mut doc = self.json.value.as_object().cloned().unwrap_or_default();
        doc.insert("name".to_owned(), name.into());
        content::write(&doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn a_file_is_only_read_when_it_is_one_of_a_sensible_size() {
        let t = testing::ctx("themes-files");
        let problem = |name: &str, content: &[u8]| {
            let path = t.file(name, content);
            read_theme(&path, false, "x").unwrap_err().english()
        };
        assert!(problem("a.json", b"{\n  \"name\": x }").contains("Line 2, column 11"));
        assert!(problem("b.json", b"{ \"name\": \"\xff\" }").contains("UTF-8"));
        assert!(problem("c.json", b"\xff\xfe{\0}\0").contains("UTF-8"));
        assert!(problem("d.json", &vec![b' '; LARGEST + 1]).contains("12 MB"));
        assert!(problem("e.json", b"").contains("Line 1"));
        assert!(problem("f.json", b"[]").contains('{'));
        fs::create_dir(t.dir().join("g.json")).unwrap();
        assert!(read_theme(&t.dir().join("g.json"), true, "x").is_err());
        assert!(read_theme(&t.dir().join("none.json"), true, "x").is_err());
        let good = t.file("h.json", "\u{feff}{ \"name\": \"Ü\" }");
        assert_eq!(read_theme(&good, false, "x").unwrap().theme.name, "Ü");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_is_not_followed() {
        let t = testing::ctx("themes-link");
        let secret = t.file("secret.json", "{ \"name\": \"secret\" }");
        let folder = Folder::of(&t.install);
        fs::create_dir_all(folder.path()).unwrap();
        std::os::unix::fs::symlink(&secret, folder.path().join("x.json")).unwrap();
        assert_eq!(folder.find("x"), None);
        let link = folder.path().join("x.json");
        assert!(read_theme(&link, false, "x").is_err());
        // One the player picked in a dialog may be a link.
        assert!(read_theme(&link, true, "x").is_ok());
    }

    #[test]
    fn a_new_name_leaves_the_rest_of_the_file_as_it_was_written() {
        let t = testing::ctx("themes-name");
        let path = t.file(
            "a.json",
            "// mine\n{ \"name\": \"A\", /* b */ \"base\": \"Gold\", }",
        );
        let read = read_theme(&path, false, "x").unwrap();
        assert_eq!(
            String::from_utf8(read.renamed("Q\"\\")).unwrap(),
            "// mine\n{ \"name\": \"Q\\\"\\\\\", /* b */ \"base\": \"Gold\", }"
        );
        let path = t.file("b.json", "{ \"base\": \"Gold\" }");
        let read = read_theme(&path, false, "x").unwrap().renamed("B");
        let doc: Value = serde_json::from_slice(&read).unwrap();
        assert_eq!(doc, serde_json::json!({ "base": "Gold", "name": "B" }));
    }

    #[test]
    fn new_files_never_replace_one_and_each_launcher_waits_for_the_other() {
        let t = testing::ctx("themes-two");
        let [a, b] = [(); 2].map(|()| Folder::of(&t.install));
        let write = |folder: &Folder, n: usize| {
            for i in 0..20 {
                let lock = folder.lock().unwrap();
                folder.add("Neon", format!("{n} {i}").as_bytes()).unwrap();
                drop(lock);
                // The other one gets its turn: it looks for the lock every few milliseconds.
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| write(&a, 1));
            scope.spawn(|| write(&b, 2));
        });
        let mut content: Vec<_> = a
            .list()
            .iter()
            .map(|f| fs::read(&f.path).unwrap())
            .collect();
        content.sort();
        content.dedup();
        assert_eq!(content.len(), 40);
        // Something else has the name.
        fs::create_dir(a.path().join("gold.json")).unwrap();
        assert_eq!(a.add("Gold", b"x").unwrap(), "gold-2");
    }

    #[test]
    fn each_install_has_its_own_theme_and_a_choice_is_only_forgotten_once() {
        let t = testing::ctx("themes-installs");
        let one = Folder::of(&t.install);
        let two = Folder {
            install: "other".to_owned(),
            ..one.clone()
        };
        one.set_marker("a", "Red", "").unwrap();
        let first = one.marker().unwrap();
        assert_eq!(two.marker(), None);
        two.set_marker("b", "Gold", "").unwrap();
        // Another launcher picked again after this one had looked.
        one.set_marker("c", "Red", "").unwrap();
        one.forget(&first).unwrap();
        assert_eq!(one.marker().unwrap().id, "c");
        one.forget(&one.marker().unwrap()).unwrap();
        assert_eq!(
            (one.marker(), two.marker().unwrap().id),
            (None, "b".to_owned())
        );
        assert!(one.list().is_empty());
        fs::write(one.path().join(ACTIVE), "{ broken").unwrap();
        assert_eq!(two.marker(), None);
        one.set_marker("a", "Red", "").unwrap();
        assert!(one.marker().is_some());
    }
}
