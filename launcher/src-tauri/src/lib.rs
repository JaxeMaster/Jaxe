//! The jaxe launcher: a window over an install's `jaxe.ini`. It grows beside `release/jaxe.ps1` until it can replace
//! it; `launcher/PORTING.md` says what is done.

pub mod cli;
pub mod ctx;
pub mod files;
pub mod hardware;
pub mod ini;
pub mod install;
pub mod launch;
mod lens;
pub mod pairs;
pub mod schema;
pub mod settings;
pub mod shaders;
pub mod store;
pub mod testing;
pub mod text;
pub mod transfer;
pub mod ui;

mod actions;
mod addons;
mod backend;
mod controls;
mod fixes;
mod job;
mod mcp;
mod net;
mod neural;
mod open;
mod play;
mod process;
mod reports;
mod saves;
mod start;
mod themes;
mod title;
mod tune;
mod updates;
mod window;

use std::process::ExitCode;
use std::time::Duration;

use tauri::{Manager, RunEvent, WindowEvent};

use backend::Backend;
use cli::Line;
use install::{Install, ROOT_VARIABLE};

/// How long a job may take to stop when the launcher closes, so that it does not leave half of its work.
const STOPPING: Duration = Duration::from_secs(15);

/// There is no jaxe for macOS, so there the window shows sample data and has no backend. With an install named for
/// development it works on that one's files, which allows testing them without Windows.
fn is_preview() -> bool {
    cfg!(target_os = "macos") && std::env::var_os(ROOT_VARIABLE).is_none()
}

/// Tells the backend about files over the window. On its own thread, one after the other: the program the files come from
/// waits for the window's answer.
#[cfg(windows)]
fn hear(app: tauri::AppHandle) -> impl Fn(tauri::DragDropEvent) + 'static {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for event in told {
            if let Some(backend) = app.try_state::<Backend>() {
                backend.drag(&event);
            }
        }
    });
    move |event| {
        let _ = tell.send(event);
    }
}

pub fn run() -> ExitCode {
    let words = std::env::args_os().skip(1);
    let words: Vec<_> = words
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    if let Some(level) = cli::mcp(&words) {
        return mcp::serve::run(level).into();
    }
    let preview = is_preview();
    let line = if preview {
        Line::default()
    } else {
        let line = Line::parse(words);
        match start::windowless::check(line) {
            Ok(line) => {
                if line.options.default_theme {
                    themes::default_theme();
                }
                if line.is_windowless() {
                    return start::windowless::run(&line).into();
                }
                line
            }
            Err(code) => return code.into(),
        }
    };
    // Tauri would say so in a box and stay until that is closed, while the launcher that waits can open its own window.
    if updates::ready::is_awaited() && tauri::webview_version().is_err() {
        return ExitCode::FAILURE;
    }
    let mut builder = tauri::Builder::default();
    if !preview {
        builder =
            builder
                .plugin(tauri_plugin_dialog::init())
                .invoke_handler(tauri::generate_handler![
                    backend::boot,
                    backend::save_settings,
                    backend::open_item,
                    backend::run,
                    backend::answer,
                    backend::cancel,
                ]);
    }
    builder
        .setup(move |app| {
            let install = if preview { None } else { Install::find() };
            let title = install
                .as_ref()
                .map_or_else(|| "jaxe+".to_owned(), |i| format!("jaxe+ {}", i.version()));
            let theme = install
                .as_ref()
                .and_then(|i| std::fs::read(i.ini()).ok())
                .map(|bytes| {
                    settings::Settings::read(&ini::Document::decode(&bytes))
                        .get("Theme")
                        .to_owned()
                })
                .unwrap_or_default();
            // Before the window, which asks for it at once.
            if !preview {
                app.manage(Backend::new(
                    install,
                    line.options.clone(),
                    app.handle().clone(),
                ));
            }
            let _window = window::create(app, &title, &theme, preview)?;
            #[cfg(windows)]
            if !preview {
                window::files::receive(&_window, hear(app.handle().clone()));
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the launcher's window could not be opened")
        .run(|app, event| match event {
            RunEvent::WindowEvent {
                event: WindowEvent::CloseRequested { .. },
                ..
            }
            | RunEvent::ExitRequested { .. } => window::remember(app),
            // Files over the window. The page does not listen for them: Rust picks what to do with the paths. On Windows
            // they come from `window::files`.
            RunEvent::WindowEvent {
                event: WindowEvent::DragDrop(event),
                ..
            } => {
                if let Some(backend) = app.try_state::<Backend>() {
                    backend.drag(&event);
                }
            }
            RunEvent::Exit => {
                if let Some(backend) = app.try_state::<Backend>() {
                    backend.close(STOPPING);
                }
            }
            _ => {}
        });
    ExitCode::SUCCESS
}
