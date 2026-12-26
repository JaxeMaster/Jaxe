//! What every part of the backend works with: the install, its settings, the running job, and the way to the window.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use serde_json::{Value, json};

use crate::cli::Options;
use crate::hardware::Machine;
use crate::install::Install;
use crate::job::Jobs;
use crate::play;
use crate::reports;
use crate::settings::Settings;
use crate::start::Game;
use crate::store::{SaveError, Snapshot, Store};
use crate::text::Text;
use crate::themes;
use crate::ui::Pick;

/// Sent with a `Snapshot` when `jaxe.ini` changed other than by the window's own save.
pub const SETTINGS_CHANGED: &str = "settings-changed";

/// Sent with `{ name, value }` when something the window shows changed.
const FACT: &str = "fact";

/// The window, or what stands in for it.
pub trait Window: Send + Sync {
    fn emit(&self, event: &str, payload: Value);
    fn pick(&self, pick: Pick) -> Option<PathBuf>;
    /// Asks in a dialog of the system's, which the web view cannot answer.
    fn allows(&self, _question: &Text) -> bool {
        false
    }
    /// Steps aside while the game runs, and comes back to the front.
    fn show(&self, _on: bool) {}
    /// Steps aside for a run the launcher makes by itself, Tune or the benchmark: into the task bar, where the player
    /// finds it to give up. It takes the focus from nothing. `show(true)` brings it back.
    fn set_aside(&self) {}
    /// The text in the task bar.
    fn title(&self, _text: &str) {}
    /// Closes the launcher, after an update for one.
    fn exit(&self) {}
}

/// No window, for `-NoGui`.
pub struct NoWindow;

impl Window for NoWindow {
    fn emit(&self, _: &str, _: Value) {}

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        None
    }
}

pub struct Ctx {
    pub install: Install,
    pub store: Store,
    pub jobs: Jobs,
    pub machine: Machine,
    pub game: Game,
    pub play: play::State,
    pub options: Options,
    pub window: Box<dyn Window>,
    pub reports: reports::State,
    pub themes: themes::State,
    facts: Mutex<BTreeMap<&'static str, Value>>,
    touched: SyncSender<()>,
    touches: Mutex<Receiver<()>>,
}

impl Ctx {
    pub fn new(install: Install, options: Options, window: Box<dyn Window>) -> Arc<Self> {
        let store = Store::new(install.ini());
        let (touched, touches) = sync_channel(1);
        Arc::new(Self {
            install,
            store,
            jobs: Jobs::default(),
            machine: Machine::new(options.rx6700_test),
            game: Game::default(),
            play: play::State::default(),
            themes: themes::State::new(options.default_theme),
            options,
            window,
            reports: reports::State::default(),
            facts: Mutex::default(),
            touched,
            touches: Mutex::new(touches),
        })
    }

    pub fn emit(&self, event: &str, payload: &impl Serialize) {
        let payload = serde_json::to_value(payload).expect("events are plain data");
        self.window.emit(event, payload);
    }

    /// Asks for a file or a folder. Waits, so never on the main thread.
    pub fn pick(&self, pick: Pick) -> Option<PathBuf> {
        self.window.pick(pick)
    }

    /// The settings as `jaxe.ini` has them now.
    pub fn settings(&self) -> Settings {
        self.store.settings()
    }

    /// Saves settings of the launcher's own accord, such as a game folder, and shows them in the window.
    pub fn change(&self, changes: &[(&str, &str)]) -> Result<Snapshot, SaveError> {
        let snapshot = self.store.put(changes)?;
        self.show_settings(&snapshot);
        Ok(snapshot)
    }

    /// Tells the window about settings that this launcher changed or made. It names what another program changed, but
    /// here whatever did it has its own message.
    pub fn show_settings(&self, snapshot: &Snapshot) {
        let mut news = serde_json::to_value(snapshot).expect("settings are plain data");
        news["own"] = true.into();
        self.emit(SETTINGS_CHANGED, &news);
        self.touch();
    }

    /// Something the window shows: `null` until it is known. It is told when the value is another one.
    pub fn fact(&self, name: &'static str, value: &impl Serialize) {
        let value = serde_json::to_value(value).expect("facts are plain data");
        let mut facts = self.facts.lock().unwrap_or_else(PoisonError::into_inner);
        if facts.get(name) != Some(&value) {
            facts.insert(name, value.clone());
            // Under the lock, so that two changes arrive in their order.
            self.emit(FACT, &json!({ "name": name, "value": value }));
        }
    }

    pub fn facts(&self) -> BTreeMap<&'static str, Value> {
        self.facts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The settings or files the facts come from changed: `actions::refresh` runs soon, on its own thread.
    pub fn touch(&self) {
        // Full means that one is waiting already.
        let _ = self.touched.try_send(());
    }

    /// Waits for the next `touch`.
    pub fn wait_for_touch(&self) {
        let _ = self
            .touches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv();
    }
}
