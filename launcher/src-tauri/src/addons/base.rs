//! What every add-on works with: the install's folders, the network, and what this launcher found out since it started.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::add::Staged;
use super::manage::Known;
use crate::ctx::Ctx;
use crate::text;
use crate::text::{Arg, Text};
use crate::ui::{Done, Pick, Question, Stop, Ui};
use crate::{net, process};

/// The network, or a test's stand-in for it.
pub trait Web: Send + Sync {
    fn text(&self, url: &str, seconds: u64) -> io::Result<String>;
    /// The address `url` sends to, without going there.
    fn redirect(&self, url: &str, seconds: u64) -> io::Result<String>;
    /// Downloads `url` to `to` when it is the file with this SHA-256.
    fn file(&self, ui: &dyn Ui, file: Download, to: &Path, seconds: u64) -> Done;
}

pub struct Download<'a> {
    /// What the player reads.
    pub name: &'a str,
    pub url: &'a str,
    pub sha: &'a str,
}

struct Internet;

impl Web for Internet {
    fn text(&self, url: &str, seconds: u64) -> io::Result<String> {
        net::get_text(url, seconds)
    }

    fn redirect(&self, url: &str, seconds: u64) -> io::Result<String> {
        let request = net::agent(url, seconds)?.get(url);
        let answer = request
            .config()
            .max_redirects(0)
            .build()
            .call()
            .map_err(io::Error::other)?;
        let to = answer.headers().get("location").map(|to| to.to_str());
        match to {
            Some(Ok(to)) => Ok(to.to_owned()),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn file(&self, ui: &dyn Ui, file: Download, to: &Path, seconds: u64) -> Done {
        net::download_checked(ui, file.name, &[file.url], file.sha, to, seconds)
    }
}

/// What the PowerShell launcher keeps in `$script:` variables until it is closed.
#[derive(Default)]
pub struct Session {
    /// For the log, in English: `$script:viseNote`.
    pub vise_note: String,
    /// Why VISE is not in use: `$script:viseWhy`.
    pub vise_why: Option<Text>,
    /// The file in `bin` that may be another mod's: `$script:viseConflict`.
    pub vise_conflict: Option<&'static str>,
    pub vise_checked: bool,
    pub vise_remove_failed: bool,
    pub active_vise: super::vise_files::Active,
    /// The hashes of VISE's loaders as this launcher put them into `bin`.
    pub loaders: HashMap<&'static str, String>,
    /// Still applies when writing the pause marker failed.
    pub paused_downloads: std::collections::HashSet<&'static str>,
    pub sixm_checked: bool,
    pub sixm_why: Option<Text>,
    /// The mods of the open Mod Order dialog, which names them by their place in here.
    pub order: Vec<String>,
    /// The files of the open Delete Mod dialog, which names them in the same way.
    pub files: Vec<PathBuf>,
    /// The files of the list on the Mods page.
    pub known: Known,
    /// The copy of a file that the player may add as a mod, while the page shows what it is.
    pub adding: Option<Arc<Staged>>,
    /// How many such copies there were: the number of the next one names it.
    pub looks: u64,
}

#[derive(Clone)]
pub struct Base {
    pub root: PathBuf,
    /// `%LOCALAPPDATA%\jaxe`
    pub shared: PathBuf,
    pub web: Arc<dyn Web>,
    session: Arc<Mutex<Session>>,
    pub game_open: fn() -> bool,
    /// `Test-AddonApp`: whether an app has registered this kind of link.
    pub has_app: fn(&str) -> bool,
    /// How long to wait for another launcher to put its files in place.
    pub patience: Duration,
}

const PATIENCE: Duration = Duration::from_secs(60);

impl Base {
    pub fn of(ctx: &Ctx) -> Self {
        // One launcher works with one install; the tests of one program with many.
        static SESSIONS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<Session>>>>> = OnceLock::new();
        let mut sessions = SESSIONS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let root = ctx.install.root.clone();
        Self {
            shared: ctx.install.shared(),
            web: Arc::new(Internet),
            session: sessions.entry(root.clone()).or_default().clone(),
            // Tests run beside each other, some with a stand-in for the engine.
            game_open: || !cfg!(test) && process::engine_running(),
            has_app,
            patience: PATIENCE,
            root,
        }
    }

    #[cfg(test)]
    pub fn testing(root: &Path, web: Arc<dyn Web>) -> Self {
        Self {
            root: root.to_owned(),
            shared: root.join("shared"),
            web,
            session: Arc::default(),
            game_open: || false,
            has_app: |_| true,
            patience: PATIENCE,
        }
    }

    /// Never held while something else is called.
    pub fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }

    /// The folders the engine loads mods from.
    pub fn mod_folders(&self) -> [PathBuf; 3] {
        [
            self.mods(),
            self.bin().join("mods"),
            self.shared.join("mods"),
        ]
    }

    pub fn note(&self, more: &str) {
        self.session().vise_note.push_str(more);
    }
}

#[cfg(windows)]
fn has_app(link: &str) -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW,
    };
    let name: Vec<u16> = link.encode_utf16().chain([0]).collect();
    let mut key = std::ptr::null_mut();
    // SAFETY: the name ends in a zero and outlives the call; the key is closed once when it was opened.
    unsafe {
        let found = RegOpenKeyExW(HKEY_CLASSES_ROOT, name.as_ptr(), 0, KEY_READ, &mut key) == 0;
        if found {
            RegCloseKey(key);
        }
        found
    }
}

#[cfg(not(windows))]
fn has_app(_: &str) -> bool {
    false
}

/// `Invoke-Background`: the work on a thread of its own, waited for at most this long. `None` when it was not done by
/// then. The work is told to stop in that case and when the player gives up, but not waited for: what it has made it
/// removes by itself, so it works in a `TempDir` of its own.
pub fn limited<T: Send + 'static>(
    ui: &dyn Ui,
    seconds: u64,
    work: impl FnOnce(&dyn Ui) -> T + Send + 'static,
) -> Done<Option<T>> {
    let (news, told) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let relay = Relay {
        news: news.clone(),
        stop: stop.clone(),
    };
    thread::spawn(move || {
        let result = work(&relay);
        let _ = news.send(News::Result(result));
    });
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if ui.cancelled() || left.is_zero() {
            stop.store(true, Ordering::Relaxed);
            ui.check()?;
            return Ok(None);
        }
        match told.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(News::Step(text, part)) => ui.step(text, part),
            Ok(News::Result(result)) => return Ok(Some(result)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

enum News<T> {
    Step(Text, Option<f64>),
    Result(T),
}

/// Only steps get through: questions belong to the thread that waits.
struct Relay<T> {
    news: Sender<News<T>>,
    stop: Arc<AtomicBool>,
}

impl<T: Send> Ui for Relay<T> {
    fn step(&self, text: Text, part: Option<f64>) {
        let _ = self.news.send(News::Step(text, part));
    }

    fn ask(&self, _: Question) -> Option<usize> {
        None
    }

    fn toast(&self, _: &'static str, _: Text) {}

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        None
    }

    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Why something failed, as a part of a sentence.
pub fn why(stop: Stop) -> Text {
    let Stop::Failed(lines) = stop else {
        return text!("addons.why.late");
    };
    match lines.into_iter().next() {
        Some(text) if text.key == "app.fileError" => {
            let reason = text.args.into_iter().next();
            Text {
                key: "addons.why.other".to_owned(),
                args: vec![reason.unwrap_or(Arg::Plain(String::new()))],
            }
        }
        Some(text) if text.key == "app.wrongFile" => text!("addons.why.checksum"),
        Some(text) => text,
        None => text!("addons.why.late"),
    }
}

/// A release on GitHub, as much of it as is used.
#[derive(Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub digest: Option<String>,
}

impl Asset {
    /// The SHA-256 GitHub lists for the file.
    pub fn sha(&self) -> Option<&str> {
        let sha = self.digest.as_deref()?.strip_prefix("sha256:")?;
        is_sha(sha).then_some(sha)
    }
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// A release by its tag, with these files at their plain download links.
    pub fn by_tag(repo: &str, tag: &str, files: &[&str]) -> Self {
        let link = |name: &&str| Asset {
            name: (*name).to_owned(),
            browser_download_url: format!(
                "https://github.com/{repo}/releases/download/{tag}/{name}"
            ),
            digest: None,
        };
        Self {
            tag_name: tag.to_owned(),
            draft: false,
            prerelease: false,
            assets: files.iter().map(link).collect(),
        }
    }
}

/// What GitHub's API answers for `repos/<repo>/<what>`.
pub fn github<T: for<'a> Deserialize<'a>>(
    web: &dyn Web,
    repo: &str,
    what: &str,
    seconds: u64,
) -> io::Result<T> {
    let url = format!("https://api.github.com/repos/{repo}/{what}");
    serde_json::from_str(&web.text(&url, seconds)?).map_err(io::Error::other)
}

/// The tag of the latest release from where its page sends to. The API allows 60 asks an hour per address (every check
/// of the launcher counts): this is for when it says no.
pub fn latest_tag(web: &dyn Web, repo: &str, seconds: u64) -> io::Result<String> {
    let to = web.redirect(
        &format!("https://github.com/{repo}/releases/latest"),
        seconds,
    )?;
    Ok(to.rsplit('/').next().unwrap_or_default().to_owned())
}

pub fn is_sha(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The hash a `SHA256SUMS.txt` has for a file.
pub fn listed_sha<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (sha, file) = line.split_once(char::is_whitespace)?;
        let file = file.trim();
        let file = file.strip_prefix('*').unwrap_or(file);
        (is_sha(sha) && file.eq_ignore_ascii_case(name)).then_some(sha)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::Script;

    #[test]
    fn work_that_takes_too_long_is_given_up_and_told_to_stop() {
        let ui = Script::default();
        assert_eq!(limited(&ui, 5, |_| 7), Ok(Some(7)));
        assert_eq!(limited(&ui, 5, |_| panic!("on purpose")), Ok(None::<()>));
        let (stopped, told) = mpsc::channel();
        let slow = move |ui: &dyn Ui| {
            while !ui.cancelled() {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = stopped.send(());
        };
        assert_eq!(limited(&ui, 0, slow), Ok(None));
        told.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn giving_up_does_not_wait_for_the_work() {
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        let (end, wait) = mpsc::channel::<()>();
        let result = limited(&ui, 60, move |_| wait.recv().is_ok());
        assert_eq!(result, Err(Stop::Cancelled));
        drop(end);
    }

    #[test]
    fn a_hash_is_found_by_the_whole_file_name_only() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let sums = format!("{a}  x-sixm.dll\r\n{b} *sixm.dll\r\nshort sixm_host.dll\n");
        assert_eq!(listed_sha(&sums, "SIXM.dll"), Some(b.as_str()));
        assert_eq!(listed_sha(&sums, "sixm_host.dll"), None);
        assert_eq!(listed_sha(&sums, "dll"), None);
    }
}
