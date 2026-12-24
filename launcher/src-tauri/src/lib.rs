//! The jaxe launcher: a window over an install's `jaxe.ini`. It grows beside `release/jaxe.ps1` until it can replace
//! it; `launcher/PORTING.md` says what is done.

pub mod ini;
pub mod schema;
pub mod settings;
pub mod store;

mod backend;
mod install;
mod open;
mod window;

use tauri::Manager;

use backend::Backend;
use install::{Install, ROOT_VARIABLE};

/// There is no jaxe for macOS, so there the window shows sample data and has no backend. With an install named for
/// development it works on that one's files, which allows testing them without Windows.
fn is_preview() -> bool {
    cfg!(target_os = "macos") && std::env::var_os(ROOT_VARIABLE).is_none()
}

pub fn run() {
    let preview = is_preview();
    let mut builder = tauri::Builder::default();
    if !preview {
        builder = builder
            .manage(Backend::new(Install::find()))
            .invoke_handler(tauri::generate_handler![
                backend::boot,
                backend::save_settings,
                backend::open_item,
            ]);
    }
    builder
        .setup(move |app| {
            let backend = app.try_state::<Backend>();
            let install = backend.as_ref().and_then(|b| b.install());
            let title =
                install.map_or_else(|| "jaxe+".to_owned(), |i| format!("jaxe+ {}", i.version()));
            let theme = install
                .and_then(|i| std::fs::read(i.ini()).ok())
                .map(|bytes| {
                    settings::Settings::read(&ini::Document::decode(&bytes))
                        .get("Theme")
                        .to_owned()
                })
                .unwrap_or_default();
            window::create(app, &title, &theme, preview)?;
            if let Some(backend) = backend {
                backend.watch(app.handle().clone());
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the launcher's window could not be opened");
}
