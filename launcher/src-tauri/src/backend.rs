//! The commands the window can call, and the watch on `jaxe.ini`. Nothing here takes a path, an address or a command
//! line from the window.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};

use crate::install::Install;
use crate::open::{Item, OpenError, open};
use crate::store::{SaveError, Snapshot, Store};

/// Sent with a `Snapshot` when another program changed `jaxe.ini`.
const SETTINGS_CHANGED: &str = "settings-changed";
const WATCH_EVERY: Duration = Duration::from_secs(1);

/// `None` when there is no install around this program.
pub struct Backend {
    install: Option<Install>,
    store: Option<Arc<Store>>,
}

impl Backend {
    pub fn new(install: Option<Install>) -> Self {
        let store = install.as_ref().map(|i| Arc::new(Store::new(i.ini())));
        Self { install, store }
    }

    pub fn install(&self) -> Option<&Install> {
        self.install.as_ref()
    }

    /// Tells the window about changes from outside, for as long as the launcher runs.
    pub fn watch<R: Runtime>(&self, app: AppHandle<R>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        thread::spawn(move || {
            loop {
                thread::sleep(WATCH_EVERY);
                if let Some(snapshot) = store.poll() {
                    let _ = app.emit(SETTINGS_CHANGED, snapshot);
                }
            }
        });
    }
}

#[derive(Serialize)]
pub struct Boot {
    version: String,
    /// The older engine for RX 6000 cards is installed. Some settings do nothing with it.
    rx6000: bool,
    /// `None` when no install was found.
    settings: Option<Snapshot>,
}

#[tauri::command(async)]
pub fn boot(backend: State<'_, Backend>) -> Boot {
    Boot {
        version: backend.install().map(Install::version).unwrap_or_default(),
        rx6000: backend.install().is_some_and(Install::has_rx6000_engine),
        settings: backend.store.as_ref().map(|store| store.load()),
    }
}

#[tauri::command(async)]
pub fn save_settings(
    backend: State<'_, Backend>,
    changes: BTreeMap<String, String>,
) -> Result<Snapshot, SaveError> {
    backend
        .store
        .as_ref()
        .ok_or(SaveError::Missing)?
        .save(&changes)
}

#[tauri::command(async)]
pub fn open_item(backend: State<'_, Backend>, item: Item) -> Result<(), OpenError> {
    open(item, backend.install())
}
