//! `jaxe.ini` on disk, shared with the PowerShell launcher and the player's editor: every save starts from what the
//! file holds at that moment, and changes made elsewhere are noticed.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::files::write_new;
use crate::ini::Document;
use crate::schema::{new_places, schema};
use crate::settings::{Settings, apply};

/// How long another program may keep the file before a read or write gives up.
const PATIENCE: Duration = Duration::from_secs(2);
/// A file changed this recently may still be being written: `Set-Content` empties it first and fills it after.
const SETTLED: Duration = Duration::from_secs(1);
const PAUSE: Duration = Duration::from_millis(40);
/// Keys that only this launcher has, for the tester login. `jaxe.ps1` drops them when it saves. Private, so no
/// snapshot has them.
const NEWER: [&str; 1] = ["TesterName"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ready,
    /// There is no `jaxe.ini` yet: the first start makes it, with settings picked for this PC (`Store::create`).
    Missing,
    Unreadable,
}

/// What the window is told about the settings. Later ones have a higher `serial`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub serial: u64,
    pub state: State,
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveError {
    /// The window asked for something it may not set. Nothing was saved.
    Refused,
    Missing,
    /// Another program kept the file open or kept changing it.
    Busy,
    Failed,
}

#[derive(Default)]
struct Seen {
    serial: u64,
    state: Option<State>,
    stamp: Option<(SystemTime, u64)>,
    bytes: Option<Vec<u8>>,
}

pub struct Store {
    path: PathBuf,
    seen: Mutex<Seen>,
    /// The settings as they were last read, `None` before that.
    known: Mutex<Option<Settings>>,
    /// When the last read gave up, as another program kept the file open.
    kept: Mutex<Option<Instant>>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: Mutex::default(),
            known: Mutex::default(),
            kept: Mutex::default(),
        }
    }

    /// The file's bytes, `None` without one. Only the first of several reads waits for a program that keeps it open, so
    /// that the window does not stay empty for as long as all of them together.
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let kept = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = kept().is_some_and(|at| at.elapsed() < PATIENCE);
        let now = read(&self.path, if waited { Duration::ZERO } else { PATIENCE });
        *kept() = now.as_ref().is_err_and(is_busy).then(Instant::now);
        now
    }

    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn load(&self) -> Snapshot {
        self.look(&mut self.lock())
    }

    /// A snapshot if the file has changed since the last one. Compares size and time first, because reading a file
    /// can make another program's write to it fail.
    pub fn poll(&self) -> Option<Snapshot> {
        let mut seen = self.lock();
        // A file that could not be read has the same size and time once it can be: only reading tells.
        let locked = seen.state == Some(State::Unreadable);
        if stamp(&self.path) == seen.stamp && !(locked && fs::read(&self.path).is_ok()) {
            return None;
        }
        let before = (seen.state, seen.bytes.take());
        let snapshot = self.look(&mut seen);
        (before.0 != seen.state || before.1 != seen.bytes).then_some(snapshot)
    }

    /// Saves changes the window asks for. All of them must be allowed, or none is saved.
    /// `allow` asks the player about switches that name files, which the window alone cannot set.
    pub fn save(
        &self,
        changes: &BTreeMap<String, String>,
        allow: impl FnOnce(&[&str]) -> bool,
    ) -> Result<Snapshot, SaveError> {
        let changes: Vec<(String, String)> = changes
            .iter()
            .map(|(k, v)| schema().accept(k, v).map(|v| (k.clone(), v)))
            .collect::<Option<_>>()
            .ok_or(SaveError::Refused)?;
        if let Some((_, extra)) = changes.iter().find(|(key, _)| key == "Extra") {
            let settings = self.settings();
            let places = new_places(settings.get("Extra"), extra);
            if !places.is_empty() && !allow(&places) {
                return Err(SaveError::Refused);
            }
        }
        self.write(&changes)
    }

    /// Saves settings of the launcher's own accord: any key of the schema and of `NEWER`, also those the window may not set.
    pub fn put(&self, changes: &[(&str, &str)]) -> Result<Snapshot, SaveError> {
        let known =
            |key: &str| NEWER.contains(&key) || schema().defaults.iter().any(|(k, _)| k == key);
        let one_line = |value: &str| !value.contains(['\r', '\n']);
        if !changes.iter().all(|(k, v)| known(k) && one_line(v)) {
            return Err(SaveError::Refused);
        }
        let changes: Vec<_> = changes
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self.write(&changes)
    }

    fn write(&self, changes: &[(String, String)]) -> Result<Snapshot, SaveError> {
        let mut seen = self.lock();
        write(&self.path, changes)?;
        Ok(self.look(&mut seen))
    }

    /// Makes the file at the first start, complete as `Save-Settings` writes it. `Busy` when there is one by now.
    pub fn create(&self, settings: &Settings) -> Result<Snapshot, SaveError> {
        let mut seen = self.lock();
        let mut doc = Document::default();
        for (key, value) in settings.iter() {
            doc.set(key, value);
        }
        match write_new(&self.path, &doc.encode()) {
            Ok(()) => Ok(self.look(&mut seen)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(SaveError::Busy),
            Err(_) => Err(SaveError::Failed),
        }
    }

    /// The settings as the file has them now. While it cannot be read they are what they were before, as in
    /// `jaxe.ps1`, which has them in memory. Defaults when there is no file, or none that was ever read.
    pub fn settings(&self) -> Settings {
        let known = self.known();
        known.unwrap_or_else(|| Settings::read(&Document::default()))
    }

    /// As `settings`, but `None` when there is a file that was never read.
    pub fn known(&self) -> Option<Settings> {
        let now = self.read();
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Ok(bytes) = now {
            let doc = bytes.as_deref().map(Document::decode).unwrap_or_default();
            *known = Some(Settings::read(&doc));
        }
        known.clone()
    }

    /// A line of the file as it is, also of a key the schema does not know.
    pub fn raw(&self, key: &str) -> Option<String> {
        let bytes = self.read().ok().flatten()?;
        Document::decode(&bytes).get(key).map(str::to_owned)
    }

    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// The file, or why it cannot be read.
    fn document(&self) -> Result<Document, SaveError> {
        match self.read() {
            Ok(Some(bytes)) => Ok(Document::decode(&bytes)),
            Ok(None) => Err(SaveError::Missing),
            Err(error) if is_busy(&error) => Err(SaveError::Busy),
            Err(_) => Err(SaveError::Failed),
        }
    }

    /// As `settings`, or why the file cannot be read: for those who must not take the defaults for the player's.
    pub fn current(&self) -> Result<Settings, SaveError> {
        self.document().map(|document| Settings::read(&document))
    }

    /// The lines of these keys as they are, none without a file. For what must stay private, a file that cannot be read
    /// is not the same as one without them.
    pub fn private(&self, keys: &[&str]) -> Result<Vec<String>, SaveError> {
        match self.document() {
            Ok(file) => {
                let values = keys.iter().filter_map(|key| file.get(key));
                Ok(values.map(str::to_owned).collect())
            }
            Err(SaveError::Missing) => Ok(vec![]),
            Err(error) => Err(error),
        }
    }

    fn look(&self, seen: &mut Seen) -> Snapshot {
        // The time first: a change made while reading then shows at the next poll.
        seen.stamp = stamp(&self.path);
        seen.serial += 1;
        let (state, bytes) = match self.read() {
            Ok(Some(bytes)) => (State::Ready, Some(bytes)),
            Ok(None) => (State::Missing, None),
            Err(_) => (State::Unreadable, None),
        };
        let mut settings =
            Settings::read(&bytes.as_deref().map(Document::decode).unwrap_or_default());
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if state != State::Unreadable {
            *known = Some(settings.clone());
        } else if let Some(before) = &*known {
            settings = before.clone();
        }
        drop(known);
        let values = schema()
            .visible()
            .map(|key| (key.to_owned(), settings.get(key).to_owned()))
            .collect();
        seen.state = Some(state);
        seen.bytes = bytes;
        Snapshot {
            serial: seen.serial,
            state,
            values,
        }
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Another program has the file open: ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
fn is_busy(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn is_read_only(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.permissions().readonly())
}

/// The file's bytes once nobody is writing it; `None` when there is no file. `patience`: how long another program may
/// keep it from being read.
fn read(path: &Path, patience: Duration) -> io::Result<Option<Vec<u8>>> {
    let start = Instant::now();
    let mut last: Option<Vec<u8>> = None;
    loop {
        match fs::read(path) {
            Ok(bytes) => {
                let old = stamp(path)
                    .is_some_and(|(changed, _)| changed.elapsed().is_ok_and(|age| age > SETTLED));
                let same = last.as_ref() == Some(&bytes) && !bytes.is_empty();
                if old || same || start.elapsed() > PATIENCE {
                    return Ok(Some(bytes));
                }
                last = Some(bytes);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) if !is_busy(&e) || start.elapsed() >= patience => return Err(e),
            Err(_) => last = None,
        }
        sleep(PAUSE);
    }
}

fn write(path: &Path, changes: &[(String, String)]) -> Result<(), SaveError> {
    let failed = |e: io::Error| match e.kind() {
        ErrorKind::NotFound => SaveError::Missing,
        // Windows refuses to replace a read-only file in the same way as one that is in use.
        _ if is_busy(&e) && !is_read_only(path) => SaveError::Busy,
        _ => SaveError::Failed,
    };
    // A link stays a link: its target is what gets replaced.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    for _ in 0..5 {
        let before = read(path, PATIENCE)
            .map_err(failed)?
            .ok_or(SaveError::Missing)?;
        let mut doc = Document::decode(&before);
        apply(&mut doc, changes);
        let after = doc.encode();
        if after == before {
            return Ok(());
        }
        if replace(path, &before, &after).map_err(failed)? {
            return Ok(());
        }
    }
    Err(SaveError::Busy)
}

/// Puts a complete new file in place of the old one, so a crash or a full drive never leaves half a file. False when
/// another program saved in the meantime: its changes must go in first. A file that was removed stays removed.
fn replace(path: &Path, before: &[u8], after: &[u8]) -> io::Result<bool> {
    let temp = path.with_extension(format!("ini.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(after)?;
        file.sync_all()?;
        drop(file);
        let start = Instant::now();
        loop {
            // Only a file that was seen to be the old one is replaced.
            let done = match fs::read(path) {
                Ok(now) if now != before => return Ok(false),
                Ok(_) => fs::rename(&temp, path),
                Err(e) => Err(e),
            };
            match done {
                Ok(()) => return Ok(true),
                Err(e) if !is_busy(&e) || start.elapsed() > PATIENCE => return Err(e),
                Err(_) => sleep(PAUSE),
            }
        }
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A folder of its own for each test, removed afterwards.
    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "jaxe-store-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn ini(&self) -> PathBuf {
            self.0.join("jaxe.ini")
        }
        fn store(&self, text: &str) -> Store {
            fs::write(self.ini(), text).unwrap();
            Store::new(self.ini())
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn picks(changes: &[(&str, &str)]) -> BTreeMap<String, String> {
        changes
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    #[test]
    fn a_save_keeps_what_another_program_changed_since() {
        let dir = Folder::new();
        let store = dir.store("Theme=Red\r\nVSync=Off\r\nNewer=1\r\n");
        store.load();
        fs::write(dir.ini(), "Theme=Gold\r\nVSync=Off\r\nNewer=2\r\n").unwrap();
        let snapshot = store.save(&picks(&[("VSync", "On")]), |_| false).unwrap();
        assert_eq!(
            fs::read_to_string(dir.ini()).unwrap(),
            "\u{feff}Theme=Gold\r\nVSync=On\r\nNewer=2\r\n"
        );
        assert_eq!(
            (&*snapshot.values["Theme"], &*snapshot.values["VSync"]),
            ("Gold", "On")
        );
        assert_eq!(
            fs::read_dir(&dir.0).unwrap().count(),
            1,
            "no temporary file stays"
        );
    }

    #[test]
    fn a_change_from_outside_is_noticed_once_and_an_own_save_is_not() {
        let dir = Folder::new();
        let store = dir.store("Theme=Red\r\n");
        let first = store.load();
        assert_eq!(store.poll(), None);
        store
            .save(&picks(&[("Theme", "Santos")]), |_| false)
            .unwrap();
        assert_eq!(store.poll(), None);
        fs::write(dir.ini(), "Theme=Midnight\r\n").unwrap();
        let seen = store.poll().expect("the change");
        assert_eq!(seen.values["Theme"], "Midnight");
        assert!(seen.serial > first.serial);
        assert_eq!(store.poll(), None);
    }

    #[test]
    fn a_missing_file_is_reported_and_never_created() {
        let dir = Folder::new();
        let store = Store::new(dir.ini());
        assert_eq!(store.load().state, State::Missing);
        assert_eq!(
            store.save(&picks(&[("Theme", "Gold")]), |_| false),
            Err(SaveError::Missing)
        );
        assert!(!dir.ini().exists());
        fs::write(dir.ini(), "Theme=Gold\r\n").unwrap();
        assert_eq!(store.poll().expect("the new file").state, State::Ready);
        fs::remove_file(dir.ini()).unwrap();
        assert_eq!(store.poll().expect("the removal").state, State::Missing);
    }

    #[test]
    fn a_file_removed_while_a_save_is_under_way_stays_removed() {
        let dir = Folder::new();
        dir.store("Theme=Red\r\n");
        fs::remove_file(dir.ini()).unwrap();
        let result = replace(&dir.ini(), b"Theme=Red\r\n", b"Theme=Gold\r\n");
        assert_eq!(result.map_err(|e| e.kind()), Err(ErrorKind::NotFound));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0, "nothing is left");
    }

    #[test]
    fn a_file_changed_while_a_save_is_under_way_is_not_replaced() {
        let dir = Folder::new();
        dir.store("Theme=Santos\r\n");
        let result = replace(&dir.ini(), b"Theme=Red\r\n", b"Theme=Gold\r\n");
        assert!(!result.unwrap());
        assert_eq!(fs::read_to_string(dir.ini()).unwrap(), "Theme=Santos\r\n");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn a_file_that_can_be_read_again_is_noticed_although_it_has_not_changed() {
        let dir = Folder::new();
        let store = dir.store("Theme=Gold\r\n");
        let before = stamp(&dir.ini());
        let locked = testing::unreadable(&dir.ini());
        assert_eq!(store.load().state, State::Unreadable);
        assert_eq!(store.poll(), None, "still locked: nothing new");
        assert_eq!(Store::new(dir.ini()).load().values["Theme"], "Red");
        drop(locked);
        assert_eq!(stamp(&dir.ini()), before, "size and time tell nothing");
        let seen = store.poll().expect("the unlocked file");
        assert_eq!((seen.state, &*seen.values["Theme"]), (State::Ready, "Gold"));
        assert_eq!(store.poll(), None);
    }

    #[test]
    fn a_locked_file_is_reported_once_and_its_removal_too() {
        let dir = Folder::new();
        let store = dir.store("Theme=Gold\r\n");
        let before = store.load().values;
        // Written and locked, twice: the player is told once.
        for (text, told) in [("Theme=Red\r\n", true), ("Theme=Santos\r\n", false)] {
            fs::write(dir.ini(), text).unwrap();
            let _locked = testing::unreadable(&dir.ini());
            let seen = store.poll().map(|s| (s.state, s.values));
            // The window keeps showing what it had, not the defaults.
            let kept = (State::Unreadable, before.clone());
            assert_eq!(seen, told.then_some(kept), "{text}");
        }
        // Windows removes it only once it is unlocked. The store does not look in between.
        fs::remove_file(dir.ini()).unwrap();
        assert_eq!(store.poll().expect("the removal").state, State::Missing);
    }

    #[test]
    fn settings_stay_known_while_the_file_cannot_be_read() {
        let dir = Folder::new();
        let store = dir.store("Theme=Gold\r\n");
        let theme = |store: &Store| Some(store.known()?.get("Theme").to_owned());
        assert_eq!(theme(&store).as_deref(), Some("Gold"));
        // A folder cannot be read as a file.
        fs::remove_file(dir.ini()).unwrap();
        fs::create_dir(dir.ini()).unwrap();
        assert_eq!(store.load().state, State::Unreadable);
        assert_eq!(store.settings().get("Theme"), "Gold");
        assert_eq!(theme(&Store::new(dir.ini())), None);
        fs::remove_dir(dir.ini()).unwrap();
        assert_eq!(theme(&store).as_deref(), Some("Red"));
    }

    #[test]
    fn a_locked_file_is_waited_for_once() {
        let dir = Folder::new();
        let store = dir.store("Theme=Gold\r\n");
        let locked = testing::unreadable(&dir.ini());
        assert_eq!(store.load().state, State::Unreadable);
        let start = Instant::now();
        for _ in 0..3 {
            assert!(store.known().is_none());
        }
        assert!(start.elapsed() < PATIENCE, "{:?}", start.elapsed());
        drop(locked);
        assert_eq!(store.settings().get("Theme"), "Gold");
    }

    #[test]
    fn a_switch_that_names_a_file_is_saved_once_the_player_allows_it() {
        let dir = Folder::new();
        let store = dir.store("Extra=JAXE_LOG=D:\\log\r\n");
        let extra = r"JAXE_LOG=D:\log;JAXE_COOP_DLL=D:\x.dll;JAXE_VSYNC=1";
        let changes = picks(&[("Extra", extra), ("Theme", "Gold")]);
        let refused = store.save(&changes, |places| {
            assert_eq!(places, [r"JAXE_COOP_DLL=D:\x.dll"]);
            false
        });
        assert_eq!(refused, Err(SaveError::Refused));
        assert_eq!(store.settings().get("Theme"), "Red");
        store.save(&changes, |_| true).unwrap();
        assert_eq!(store.settings().get("Extra"), extra);
        // It is not asked about again.
        store.save(&changes, |_| false).unwrap();
    }

    #[test]
    fn one_refused_change_saves_nothing() {
        let dir = Folder::new();
        let store = dir.store("Theme=Red\r\n");
        let changes = picks(&[("Theme", "Gold"), ("TesterKey", "x")]);
        assert_eq!(store.save(&changes, |_| false), Err(SaveError::Refused));
        assert_eq!(fs::read_to_string(dir.ini()).unwrap(), "Theme=Red\r\n");
    }

    #[test]
    fn private_keys_stay_in_the_file_and_out_of_the_snapshot() {
        let dir = Folder::new();
        let store = dir.store("TesterKey=jxt_private\r\nGameDir=C:\\Games\r\nTheme=Red\r\n");
        let snapshot = store.save(&picks(&[("Theme", "Gold")]), |_| false).unwrap();
        let sent = serde_json::to_string(&snapshot).unwrap();
        assert!(!sent.contains("jxt_private") && !sent.contains("Games"));
        assert!(
            fs::read_to_string(dir.ini())
                .unwrap()
                .contains("TesterKey=jxt_private\r\n")
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_read_only_file_is_not_said_to_be_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = Folder::new();
        let store = dir.store("Theme=Red\r\n");
        let read_only = |on| {
            let mut may = fs::metadata(dir.ini()).unwrap().permissions();
            may.set_readonly(on);
            fs::set_permissions(dir.ini(), may).unwrap();
        };
        let save = || store.save(&picks(&[("Theme", "Gold")]), |_| false);
        read_only(true);
        assert_eq!(save(), Err(SaveError::Failed));
        read_only(false);
        // Another program that lets others read but not replace it.
        let held = File::options().read(true).share_mode(1).open(dir.ini());
        assert_eq!(save(), Err(SaveError::Busy));
        drop(held);
        assert_eq!(save().unwrap().values["Theme"], "Gold");
    }

    #[test]
    fn a_file_that_is_being_written_is_read_when_it_is_complete() {
        let dir = Folder::new();
        let store = dir.store("");
        let path = dir.ini();
        let writer = std::thread::spawn(move || {
            sleep(PAUSE * 3);
            fs::write(path, "Theme=Slate\r\n").unwrap();
        });
        assert_eq!(store.load().values["Theme"], "Slate");
        writer.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_written_through_the_link() {
        let dir = Folder::new();
        let real = dir.0.join("real.ini");
        fs::write(&real, "Theme=Red\r\n").unwrap();
        std::os::unix::fs::symlink(&real, dir.ini()).unwrap();
        Store::new(dir.ini())
            .save(&picks(&[("Theme", "Gold")]), |_| false)
            .unwrap();
        assert!(fs::symlink_metadata(dir.ini()).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(real).unwrap(), "\u{feff}Theme=Gold\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_leaves_the_file_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Folder::new();
        let store = dir.store("Theme=Red\r\n");
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o500)).unwrap();
        let result = store.save(&picks(&[("Theme", "Gold")]), |_| false);
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result, Err(SaveError::Failed));
        assert_eq!(fs::read_to_string(dir.ini()).unwrap(), "Theme=Red\r\n");
    }
}
