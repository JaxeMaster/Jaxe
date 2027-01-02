#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The installed launcher must serve its embedded assets even without a development server.
#[cfg(all(dev, not(debug_assertions)))]
compile_error!("Package the launcher with the Tauri custom protocol and the built frontend.");

fn main() -> std::process::ExitCode {
    jaxe_launcher::run()
}
