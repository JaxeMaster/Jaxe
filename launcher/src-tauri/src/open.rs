//! What the window may open outside itself. It names one of these; addresses and paths are only known here.

use serde::{Deserialize, Serialize};

use crate::install::Install;
use crate::schema::schema;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Item {
    /// The community server, in the player's browser.
    Community,
    /// `bin\bindings.ini`, in Notepad.
    Bindings,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenError {
    Missing,
    Failed,
}

pub fn open(item: Item, install: Option<&Install>) -> Result<(), OpenError> {
    match item {
        Item::Community => browse(&schema().community),
        Item::Bindings => {
            let file = install.map(Install::bindings).filter(|f| f.is_file());
            edit(&file.ok_or(OpenError::Missing)?)
        }
    }
}

#[cfg(windows)]
fn browse(address: &str) -> Result<(), OpenError> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, address) = (wide("open"), wide(address));
    let none = std::ptr::null();
    // SAFETY: both strings end in a zero and outlive the call; the other arguments may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            address.as_ptr(),
            none,
            none,
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; the value is not a real handle.
    if result as usize > 32 {
        Ok(())
    } else {
        Err(OpenError::Failed)
    }
}

#[cfg(windows)]
fn edit(file: &std::path::Path) -> Result<(), OpenError> {
    // With its folder: a bare name would first be looked up beside this program.
    let windows = std::env::var_os("SystemRoot").ok_or(OpenError::Failed)?;
    let notepad = std::path::Path::new(&windows)
        .join("System32")
        .join("notepad.exe");
    run(std::process::Command::new(notepad).arg(file))
}

#[cfg(not(windows))]
fn browse(address: &str) -> Result<(), OpenError> {
    run(std::process::Command::new(OPENER).arg(address))
}

#[cfg(not(windows))]
fn edit(file: &std::path::Path) -> Result<(), OpenError> {
    run(std::process::Command::new(OPENER).arg(file))
}

#[cfg(not(windows))]
const OPENER: &str = if cfg!(target_os = "macos") {
    "/usr/bin/open"
} else {
    "xdg-open"
};

fn run(command: &mut std::process::Command) -> Result<(), OpenError> {
    command.spawn().map(drop).map_err(|_| OpenError::Failed)
}
