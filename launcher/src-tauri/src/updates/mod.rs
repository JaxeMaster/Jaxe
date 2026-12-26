//! New versions: checking, choosing, installing, the release notes.

mod check;
mod install;
mod notes;
#[cfg(test)]
mod parity;
pub mod ready;
pub mod releases;
pub mod swap;

use std::io;
use std::path::Path;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;
use crate::open::browse;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Stop, Ui};
use releases::{Listed, Page, Release, Servers, Version, listed};
use swap::Lock;

/// The notes that came with the install, among the numbers of releases.
const LOCAL: &str = "local";
/// How often a new launcher tries to clear up after an update, each second.
const TRIES: u32 = 30;

/// `Check-Update -BeforePlay`: whether the game should start now. Asks nobody unless the player wants it checked. An
/// install that is half of an update does not start.
pub fn check_before_play(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done<bool> {
    if recover(&ctx.install.root)? {
        ui.say(Kind::Warning, undone(ctx));
    }
    if !ctx.settings().is("CheckUpdatesOnPlay", "On") {
        return Ok(true);
    }
    check(ctx, ui, true)
}

fn check(ctx: &Arc<Ctx>, ui: &dyn Ui, before_play: bool) -> Done<bool> {
    ui.step(text!("updates.checking"), None);
    let latest = meanwhile(ui, || Servers::default().latest())?;
    check::decide(&ctx.install.version(), ui, before_play, latest, |release| {
        install::install(ctx, ui, release)
    })
}

/// Does something that cannot be interrupted, such as a request, and lets the player give up on it.
fn meanwhile<T: Send + 'static>(
    ui: &dyn Ui,
    act: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Done<io::Result<T>> {
    let (done, wait) = channel();
    thread::spawn(move || done.send(act()));
    loop {
        match wait.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => return Ok(result),
            Err(RecvTimeoutError::Timeout) => ui.check()?,
            Err(RecvTimeoutError::Disconnected) => return Err(text!("app.jobCrashed").into()),
        }
    }
}

pub fn begin(ctx: &Arc<Ctx>) {
    start(ctx, ready::asked(), Duration::from_secs(1));
}

/// `asked`: the name for the answer to the launcher that started this one after an update.
fn start(ctx: &Arc<Ctx>, asked: Option<String>, pause: Duration) {
    if asked.is_some_and(|name| !ready::answer(&name)) {
        // That launcher gave up on this one, and is taking the update back.
        return ctx.window.exit();
    }
    // At once, as the install may be half of an update. The launcher that has just installed one still has the lock.
    let mut result = recover(&ctx.install.root);
    let ctx = ctx.clone();
    thread::spawn(move || {
        let root = &ctx.install.root;
        for tries in 0..=TRIES {
            match result {
                Ok(true) => tell(&ctx, undone(&ctx)),
                Err(Stop::Failed(lines)) if tries == TRIES => tell(&ctx, lines),
                _ => {}
            }
            // The old launcher's program can only be deleted once it has closed.
            if tries == TRIES || !swap::is_unsettled(root) {
                break;
            }
            thread::sleep(pause);
            result = recover(root);
        }
    });
}

pub fn refresh(_: &Arc<Ctx>) {}

/// Takes back an update that was interrupted, when no other launcher is at it. Whether there was one. An error says what
/// the player can do.
pub fn recover(root: &Path) -> Done<bool> {
    if !swap::is_unsettled(root) {
        return Ok(false);
    }
    let _lock = Lock::take(root).map_err(|_| text!("updates.locked"))?;
    swap::settle(root)
}

fn undone(ctx: &Ctx) -> Vec<Text> {
    let version = ctx.install.version();
    vec![
        text!("updates.undone", &version),
        text!("updates.undoneHint"),
    ]
}

/// Another job can be first, so this waits for its turn.
fn tell(ctx: &Arc<Ctx>, lines: Vec<Text>) {
    while !ctx.jobs.closing() {
        let lines = lines.clone();
        let told = job::start(ctx, "updates.recover", |_, ui| {
            ui.say(Kind::Warning, lines);
            Ok(None)
        });
        if told.is_ok() {
            return;
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// What GitHub said last. The window names a release by its number, and only one that is in here.
#[derive(Default)]
struct Catalog {
    loading: bool,
    error: Option<Text>,
    /// How many pages are loaded.
    pages: u32,
    more: bool,
    list: Vec<Listed>,
}

static CATALOG: Mutex<Catalog> = Mutex::new(Catalog {
    loading: false,
    error: None,
    pages: 0,
    more: false,
    list: vec![],
});

fn catalog() -> MutexGuard<'static, Catalog> {
    CATALOG.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Want {
    /// The newest ones, unless they are known.
    Any,
    /// The newest ones as they are now.
    New,
    /// The next page.
    Older,
}

impl Catalog {
    /// The page to ask for, if any.
    fn start(&mut self, want: Want) -> Option<u32> {
        let page = match want {
            _ if self.loading => return None,
            Want::Any if self.pages > 0 => return None,
            Want::Older if !self.more => return None,
            Want::Older => self.pages + 1,
            Want::Any | Want::New => 1,
        };
        self.loading = true;
        self.error = None;
        Some(page)
    }

    fn receive(&mut self, page: u32, answer: io::Result<Page>) {
        self.loading = false;
        match answer {
            Ok(Page { releases, more }) => {
                let known = match page {
                    1 => vec![],
                    _ => std::mem::take(&mut self.list),
                };
                let known = known.into_iter().map(|listed| listed.release);
                self.list = listed(known.chain(releases).collect());
                self.pages = page;
                self.more = more;
            }
            Err(error) => self.error = Some(text!("release.failed", releases::why(&error))),
        }
    }

    fn find(&self, number: &str) -> Result<&Listed, Refusal> {
        let found = self.list.iter().find(|listed| listed.number == number);
        found.ok_or(Refusal::Unknown)
    }

    fn publish(&self, ctx: &Ctx) {
        #[derive(Serialize)]
        struct Fact<'a> {
            loading: bool,
            error: &'a Option<Text>,
            more: bool,
            /// The file with notes that came with the install.
            local: Option<String>,
            list: Vec<Item<'a>>,
        }
        #[derive(Serialize)]
        struct Item<'a> {
            id: &'a str,
            day: &'a str,
            size: u64,
            /// Against the installed version: `same`, `older` or `newer`.
            age: &'static str,
        }
        let mine = Version::parse(&ctx.install.version());
        let list = self.list.iter().map(|listed| Item {
            id: &listed.number,
            day: &listed.day,
            size: listed.size,
            age: age(&listed.build, mine.as_ref()),
        });
        let fact = Fact {
            loading: self.loading,
            error: &self.error,
            more: self.more,
            local: notes::local(&ctx.install.root).map(|notes| notes.title),
            list: list.collect(),
        };
        ctx.fact("releases", &fact);
    }
}

/// Without a known version of the install every release is newer.
fn age(build: &Version, mine: Option<&Version>) -> &'static str {
    match mine {
        Some(mine) if build == mine => "same",
        Some(mine) if build < mine => "older",
        _ => "newer",
    }
}

/// Loads the list on a thread of its own; the fact `releases` tells how that goes.
fn load(ctx: &Arc<Ctx>, want: Want) {
    let mut state = catalog();
    let page = state.start(want);
    state.publish(ctx);
    drop(state);
    let Some(page) = page else { return };
    let ctx = ctx.clone();
    thread::spawn(move || {
        let answer = Servers::default().page(page);
        let mut state = catalog();
        state.receive(page, answer);
        state.publish(&ctx);
    });
}

/// `Show-ReleaseSelector` after the player chose one.
fn switch(version: &str, ui: &dyn Ui, to: &Listed, install: impl FnOnce(&Release) -> Done) -> Done {
    let mut lines = vec![text!("release.confirm", version, &to.number)];
    if age(&to.build, Version::parse(version).as_ref()) == "older" {
        lines.push(text!("release.olderHint"));
    }
    match ui.confirm(lines) {
        true => install(&to.release),
        false => Ok(()),
    }
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    match name {
        "releases" => {
            load(ctx, input(value)?);
            Ok(Value::Null)
        }
        "notes" => {
            let id: String = input(value)?;
            match id == LOCAL {
                true => reply(notes::local(&ctx.install.root).ok_or(Refusal::Unknown)?),
                false => reply(notes::of(&catalog().find(&id)?.release)),
            }
        }
        "open" => {
            let id: String = input(value)?;
            let page = catalog().find(&id)?.release.page();
            browse(&page).map_err(|_| Refusal::Failed {
                lines: vec![text!("app.openFailed")],
            })?;
            Ok(Value::Null)
        }
        "install" => {
            let id: String = input(value)?;
            let to = catalog().find(&id)?.clone();
            let id = job::start(ctx, "updates.install", move |ctx, ui| {
                let install = |release: &Release| install::install(ctx, ui, release);
                switch(&ctx.install.version(), ui, &to, install).map(|()| None)
            })?;
            Ok(id.into())
        }
        "check" => {
            let id = job::start(ctx, "updates.check", |ctx, ui| {
                check(ctx, ui, false).map(|_| None)
            })?;
            Ok(id.into())
        }
        _ => Err(Refusal::Unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Script;
    use serde_json::json;
    use swap::tests::Locked;

    fn release(number: &str) -> Release {
        let address = "https://github.com/JaxeMaster/Jaxe/releases/download";
        let name = format!("jaxe-v{number}.zip");
        let asset = json!({
            "name": name,
            "browser_download_url": format!("{address}/v{number}/{name}"),
            "size": 1,
            "digest": format!("sha256:{}", "a".repeat(64)),
        });
        let release = json!({ "tag_name": format!("v{number}"), "assets": [asset] });
        serde_json::from_value(release).unwrap()
    }

    fn page(numbers: &[&str], more: bool) -> io::Result<Page> {
        let releases = numbers.iter().map(|number| release(number)).collect();
        Ok(Page { releases, more })
    }

    fn numbers(catalog: &Catalog) -> Vec<&str> {
        catalog.list.iter().map(|listed| &*listed.number).collect()
    }

    #[test]
    fn the_list_is_asked_for_once_and_grows_by_older_pages() {
        let mut catalog = Catalog::default();
        assert_eq!(catalog.start(Want::Older), None);
        assert_eq!(catalog.start(Want::Any), Some(1));
        assert_eq!(catalog.start(Want::New), None, "one request at a time");
        catalog.receive(1, page(&["1.2", "1.3"], true));
        assert_eq!(numbers(&catalog), ["1.3", "1.2"]);
        assert_eq!(catalog.start(Want::Any), None);

        assert_eq!(catalog.start(Want::Older), Some(2));
        catalog.receive(2, Err(io::Error::other("offline")));
        let error = catalog.error.as_ref().map(Text::english);
        assert_eq!(
            error.as_deref(),
            Some("Could not load GitHub releases. offline")
        );
        assert_eq!(numbers(&catalog).len(), 2, "what is known stays");
        assert_eq!(catalog.start(Want::Older), Some(2));
        assert_eq!(catalog.error, None);
        catalog.receive(2, page(&["1.1", "1.2"], false));
        assert_eq!(numbers(&catalog), ["1.3", "1.2", "1.1"]);
        assert_eq!(catalog.start(Want::Older), None);

        assert_eq!(catalog.start(Want::New), Some(1));
        catalog.receive(1, page(&["1.4"], true));
        assert_eq!(numbers(&catalog), ["1.4"]);
        assert_eq!(catalog.start(Want::Older), Some(2));
    }

    #[test]
    fn the_window_can_only_name_a_release_of_the_list() {
        let mut catalog = Catalog::default();
        catalog.receive(1, page(&["1.2"], false));
        assert!(catalog.find("1.2").is_ok());
        for name in ["", "v1.2", "1.3", "../1.2", "https://example.com/"] {
            assert_eq!(catalog.find(name).unwrap_err(), Refusal::Unknown);
        }
        let test = testing::ctx("updates-actions");
        for (name, value) in [
            ("open", json!("https://example.com/")),
            ("install", json!("9.9")),
            ("notes", json!("../../secret")),
            ("notes", json!({ "path": "x" })),
            ("releases", json!("newest")),
            ("nothing", Value::Null),
        ] {
            assert_eq!(
                action(&test.ctx, name, value),
                Err(Refusal::Unknown),
                "{name}"
            );
        }
    }

    #[test]
    fn the_window_learns_which_release_is_installed() {
        let test = testing::ctx("updates-fact");
        test.file("jaxe/version.txt", "1.2\r\n");
        test.file("jaxe/CHANGELOG.md", "# Notes");
        let mut catalog = Catalog::default();
        catalog.receive(1, page(&["1.1", "1.2", "1.3"], true));
        catalog.publish(&test.ctx);
        let item = |id, age| json!({ "id": id, "day": "", "size": 1, "age": age });
        let list = [
            item("1.3", "newer"),
            item("1.2", "same"),
            item("1.1", "older"),
        ];
        assert_eq!(
            test.ctx.facts()["releases"],
            json!({ "loading": false, "error": null, "more": true, "local": "CHANGELOG.md", "list": list })
        );
    }

    #[test]
    fn a_release_is_installed_after_a_yes_with_a_warning_for_an_older_one() {
        let list = listed(vec![release("1.3"), release("1.1")]);
        for (to, answer, lines) in [
            (&list[0], Some(0), 1),
            (&list[1], Some(0), 2),
            (&list[1], Some(1), 2),
        ] {
            let ui = Script::answering(&[answer]);
            let mut installed = None;
            let install = |release: &Release| {
                installed = Some(release.tag_name.clone());
                Ok(())
            };
            switch("1.2", &ui, to, install).unwrap();
            assert_eq!(
                installed,
                (answer == Some(0)).then(|| to.release.tag_name.clone())
            );
            assert_eq!(ui.told()[0].lines().count(), lines);
        }
    }

    #[test]
    fn the_game_starts_without_a_question_unless_the_player_wants_a_check() {
        let test = testing::ctx("updates-before-play");
        assert_eq!(check_before_play(&test.ctx, &Script::default()), Ok(true));
    }

    #[test]
    fn a_player_who_gives_up_does_not_wait_for_a_server() {
        let ui = Script::default();
        ui.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let slow = || {
            thread::sleep(Duration::from_secs(20));
            Ok(())
        };
        let start = std::time::Instant::now();
        assert_eq!(meanwhile(&ui, slow).map(|_| ()), Err(Stop::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(meanwhile(&Script::default(), || Ok(7)).unwrap().unwrap(), 7);
    }

    /// An install with the engine of an update that was interrupted.
    fn half_updated(name: &str) -> Test {
        let test = testing::ctx(name);
        for (path, content) in [
            ("bin/jaxe.exe", "new"),
            ("version.txt", "1.0"),
            (".jaxe-update/old/bin/jaxe.exe", "old"),
            (".jaxe-update/new/version.txt", "2.0"),
            (
                ".jaxe-update/journal.json",
                r#"{"was":"1.0","added":["bin/new.dll"]}"#,
            ),
            ("bin/new.dll", "new"),
        ] {
            test.file(&format!("jaxe/{path}"), content);
        }
        test
    }

    fn engine(test: &Test) -> String {
        std::fs::read_to_string(test.ctx.install.root.join("bin/jaxe.exe")).unwrap()
    }

    /// What the player is asked or told first. Closes the launcher then.
    fn told(test: &Test) -> Value {
        let start = std::time::Instant::now();
        let lines = loop {
            let news = test.events().into_iter().map(|(_, news)| news);
            if let Some(news) = news.into_iter().find(|news| news["type"] == "question") {
                break news["question"]["lines"].clone();
            }
            // On Windows each try for a locked file takes a second or two.
            assert!(start.elapsed() < Duration::from_secs(100), "not told");
            thread::sleep(Duration::from_millis(5));
        };
        test.ctx.jobs.close();
        while test.ctx.jobs.busy() {
            thread::sleep(Duration::from_millis(5));
        }
        lines
    }

    #[cfg(windows)]
    #[test]
    fn download_markers_survive_startup_after_update() {
        marked_update(false);
    }

    #[cfg(windows)]
    #[test]
    fn download_markers_survive_update_rollback() {
        marked_update(true);
    }

    #[cfg(windows)]
    fn marked_update(rollback: bool) {
        use testing::marker;
        let test = testing::ctx(if rollback {
            "marked-rollback"
        } else {
            "marked-update"
        });
        let root = &test.install.root;
        let source = swap::prepare(root).unwrap();
        std::fs::create_dir_all(source.join("bin")).unwrap();
        for name in ["jaxe.ps1", "bin/jaxe.exe", "jaxe Launcher.cmd"] {
            let file = source.join(name);
            std::fs::write(&file, "new").unwrap();
            marker::mark(&file);
        }
        let old = test.file("jaxe/bin/jaxe.exe", "old");
        marker::mark(&old);
        let other = test.file("jaxe/optiscaler/user.ini", "mine");
        marker::mark(&other);
        let restart = || {
            if rollback {
                Err(Stop::Cancelled)
            } else {
                Ok(())
            }
        };
        let result = swap::replace(root, &source, "2.0", &|| Ok(()), &restart);
        assert_eq!(result, restart());
        assert_eq!(engine(&test), if rollback { "old" } else { "new" });
        marker::check(&old);
        begin(&test.ctx);
        // Wait for the background startup worker to release its context.
        let start = std::time::Instant::now();
        while Arc::strong_count(&test.ctx) > 1 {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
        marker::check(&old);
        marker::check(&other);
    }

    #[test]
    fn an_interrupted_update_is_taken_back_when_the_launcher_starts_and_the_player_is_told() {
        let test = half_updated("updates-begin");
        begin(&test.ctx);
        assert_eq!(engine(&test), "old", "before anything else starts");
        assert!(!test.ctx.install.root.join("bin/new.dll").exists());
        let lines = json!([
            { "key": "updates.undone", "args": ["1.0"] },
            { "key": "updates.undoneHint", "args": [] },
        ]);
        assert_eq!(told(&test), lines);
    }

    #[test]
    fn an_update_that_cannot_be_taken_back_is_told_and_the_game_does_not_start_until_it_is() {
        let test = half_updated("updates-stuck");
        let lock = Locked::new(test.ctx.install.root.join("bin/jaxe.exe"));
        start(&test.ctx, None, Duration::from_millis(1));
        let lines = told(&test);
        assert_eq!(lines[0]["key"], "updates.stuck");
        assert_eq!(lines[1]["key"], "updates.stuckHint");

        let ui = Script::default();
        let Err(Stop::Failed(lines)) = check_before_play(&test.ctx, &ui) else {
            panic!("the game would start");
        };
        assert_eq!(lines[0].key, "updates.stuck");
        // On Windows nobody can read it before.
        drop(lock);
        assert_eq!(engine(&test), "new");
        assert_eq!(check_before_play(&test.ctx, &ui), Ok(true));
        assert_eq!(engine(&test), "old");
        assert!(
            ui.told()[0].starts_with("The last update was interrupted before it was complete.")
        );
        assert_eq!(check_before_play(&test.ctx, &ui), Ok(true));
        assert_eq!(ui.told().len(), 1);
    }

    #[test]
    fn a_new_launcher_leaves_the_files_alone_while_the_one_that_started_it_has_them() {
        let test = half_updated("updates-early");
        let root = &test.ctx.install.root;
        let ready = ready::Ready::new().unwrap();
        let lock = Lock::take(root).unwrap();
        start(
            &test.ctx,
            Some(ready.name.clone()),
            Duration::from_millis(100),
        );
        assert!(ready.wait(Duration::from_millis(300)));
        assert_eq!(engine(&test), "new");
        assert!(root.join(".jaxe-update/journal.json").is_file());
        let play = check_before_play(&test.ctx, &Script::default());
        assert_eq!(play, Err(text!("updates.locked").into()));
        drop(lock);
        assert_eq!(told(&test)[0]["key"], "updates.undone");
        assert_eq!(engine(&test), "old");
    }
}
