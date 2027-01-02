//! The commands the window can call, and what tells it about changes. Nothing here takes a path, an address or a
//! command line from the window.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, Runtime, State};
use tauri_plugin_dialog::{DialogExt, FilePath, MessageDialogButtons, MessageDialogKind};

use crate::actions::{self, Refusal, Reply};
use crate::cli::Options;
use crate::ctx::{Ctx, SETTINGS_CHANGED, Window};
use crate::install::Install;
use crate::open::{Item, OpenError, open};
use crate::store::{SaveError, Snapshot};
use crate::text;
use crate::text::Text;
use crate::themes;
use crate::ui::{Pick, Picked};

const WATCH_EVERY: Duration = Duration::from_secs(1);

/// `None` when there is no install around this program.
pub struct Backend {
    ctx: Option<Arc<Ctx>>,
    begun: AtomicBool,
}

impl Backend {
    pub fn new<R: Runtime>(install: Option<Install>, options: Options, app: AppHandle<R>) -> Self {
        let ctx = install.map(|install| Ctx::new(install, options, Box::new(Main::new(app))));
        Self {
            ctx,
            begun: AtomicBool::new(false),
        }
    }

    /// Starts what runs beside the window, once it can hear about it: the watch on `jaxe.ini`, and the areas' own work.
    fn begin(&self) {
        let Some(ctx) = self
            .ctx
            .clone()
            .filter(|_| !self.begun.swap(true, Ordering::Relaxed))
        else {
            return;
        };
        let watcher = ctx.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(WATCH_EVERY);
                if let Some(snapshot) = watcher.store.poll() {
                    watcher.emit(SETTINGS_CHANGED, &snapshot);
                    watcher.touch();
                }
            }
        });
        thread::spawn(move || {
            actions::begin(&ctx);
            loop {
                actions::refresh(&ctx);
                ctx.wait_for_touch();
            }
        });
    }

    /// Files are dragged over the window or dropped on it.
    pub fn drag(&self, event: &DragDropEvent) {
        let Some(ctx) = &self.ctx else { return };
        match event {
            DragDropEvent::Enter { paths, .. } => crate::addons::dragged(ctx, paths),
            DragDropEvent::Drop { paths, .. } => crate::addons::dropped(ctx, paths),
            DragDropEvent::Leave => crate::addons::dragged(ctx, &[]),
            _ => {}
        }
    }

    /// Stops the running job and gives it time to put its files in order.
    pub fn close(&self, limit: Duration) {
        let Some(ctx) = &self.ctx else { return };
        ctx.jobs.close();
        ctx.machine.close();
        let start = Instant::now();
        while ctx.jobs.busy() && start.elapsed() < limit {
            thread::sleep(Duration::from_millis(20));
        }
        crate::addons::end(ctx);
    }
}

/// The launcher's window. The flag: `set_aside` wanted it in the task bar, so it comes out of there with what follows.
struct Main<R: Runtime>(AppHandle<R>, AtomicBool);

impl<R: Runtime> Main<R> {
    fn new(app: AppHandle<R>) -> Self {
        Self(app, AtomicBool::new(false))
    }

    fn with(&self, act: impl FnOnce(tauri::WebviewWindow<R>)) {
        if let Some(window) = self.0.get_webview_window("main") {
            act(window);
        }
    }
}

impl<R: Runtime> Main<R> {
    /// A text in the player's language, for the system's dialogs.
    fn say(&self, text: &Text) -> String {
        let backend = self.0.try_state::<Backend>();
        let ctx = backend.as_ref().and_then(|b| b.ctx.as_ref());
        let settings = ctx.map(|ctx| ctx.settings());
        text.in_language(settings.as_ref().map_or("", |s| s.get("Language")))
    }
}

impl<R: Runtime> Window for Main<R> {
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.0.emit(event, payload);
    }

    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        let mut dialog = self.0.dialog().file();
        if let Some(window) = self.0.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        if let Some(title) = pick.title {
            dialog = dialog.set_title(self.say(&title));
        }
        if let Some((name, extensions)) = pick.filter {
            dialog = dialog.add_filter(name, extensions);
        }
        if let Some(start) = pick.start.filter(|dir| dir.is_dir()) {
            dialog = dialog.set_directory(start);
        }
        if let Some(name) = pick.name {
            dialog = dialog.set_file_name(name);
        }
        let picked = match pick.what {
            Picked::Open => dialog.blocking_pick_file(),
            Picked::Save => dialog.blocking_save_file(),
            Picked::Folder => dialog.blocking_pick_folder(),
        };
        picked.and_then(|path: FilePath| path.into_path().ok())
    }

    fn allows(&self, question: &Text) -> bool {
        let [yes, no] = [text!("app.allow"), text!("tk.cancel")].map(|text| self.say(&text));
        let mut dialog = self.0.dialog().message(self.say(question));
        if let Some(window) = self.0.get_webview_window("main") {
            dialog = dialog.parent(&window);
        }
        dialog
            .title("jaxe")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(yes, no))
            .blocking_show()
    }

    fn show(&self, on: bool) {
        self.with(|window| {
            let _ = if on {
                // Only what `set_aside` put into the task bar comes out of it by itself.
                if self.1.swap(false, Ordering::Relaxed) {
                    let _ = window.unminimize();
                }
                window.show().and_then(|()| window.set_focus())
            } else {
                window.hide()
            };
        });
    }

    fn set_aside(&self) {
        self.with(|window| {
            // Minimising takes the focus from nothing: Windows gives it to the window below, or leaves it with the game.
            // Also when the player had it there already: what Tune and the benchmark found is theirs to see.
            let _ = window.minimize();
            self.1.store(true, Ordering::Relaxed);
        });
    }

    fn title(&self, text: &str) {
        self.with(|window| {
            let _ = window.set_title(text);
        });
    }

    fn exit(&self) {
        self.0.exit(0);
    }
}

#[derive(Serialize)]
pub struct Boot {
    version: String,
    /// `None` when no install was found.
    settings: Option<Snapshot>,
    facts: BTreeMap<&'static str, Value>,
}

#[tauri::command(async)]
pub fn boot(backend: State<'_, Backend>) -> Boot {
    let ctx = backend.ctx.as_ref();
    // Among the facts from the start, so that nothing is drawn in other colours first.
    if let Some(ctx) = ctx {
        themes::open(ctx);
    }
    let boot = Boot {
        version: ctx.map(|c| c.install.version()).unwrap_or_default(),
        settings: ctx.map(|c| c.store.load()),
        facts: ctx.map(|c| c.facts()).unwrap_or_default(),
    };
    backend.begin();
    boot
}

#[tauri::command(async)]
pub fn save_settings(
    backend: State<'_, Backend>,
    changes: BTreeMap<String, String>,
) -> Result<Snapshot, SaveError> {
    let ctx = backend.ctx.as_ref().ok_or(SaveError::Missing)?;
    let snapshot = ctx.store.save(&changes, |places| {
        ctx.window
            .allows(&text!("launch.places", &places.join("\n")))
    })?;
    ctx.touch();
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn open_item(backend: State<'_, Backend>, item: Item) -> Result<(), OpenError> {
    open(item, backend.ctx.as_deref())
}

/// Runs an action of an area, `area.action`.
#[tauri::command(async)]
pub fn run(backend: State<'_, Backend>, name: String, input: Value) -> Reply {
    let ctx = backend.ctx.as_ref().ok_or(Refusal::Unknown)?;
    actions::run(ctx, &name, input)
}

/// The button pressed in question `number` of a job; none when it was closed.
#[tauri::command]
pub fn answer(backend: State<'_, Backend>, job: u64, number: u64, button: Option<usize>) {
    if let Some(ctx) = &backend.ctx {
        ctx.jobs.answer(job, number, button);
    }
}

#[tauri::command]
pub fn cancel(backend: State<'_, Backend>) {
    if let Some(ctx) = &backend.ctx {
        ctx.jobs.cancel();
    }
}
