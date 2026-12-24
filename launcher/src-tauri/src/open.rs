//! What the launcher opens outside itself. The window names an `Item`; addresses and paths are only known here.

use std::path::Path;
use std::process::Command;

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

/// An `https` address, in the player's browser.
pub fn browse(address: &str) -> Result<(), OpenError> {
    if !address.starts_with("https://") {
        return Err(OpenError::Failed);
    }
    shell_open(address.as_ref())
}

/// A folder, in Explorer.
pub fn folder(path: &Path) -> Result<(), OpenError> {
    if !path.is_dir() {
        return Err(OpenError::Missing);
    }
    shell_open(path.as_os_str())
}

/// A text file, in Notepad.
#[cfg(windows)]
pub fn edit(file: &Path) -> Result<(), OpenError> {
    run(Command::new(crate::process::system32("notepad.exe")).arg(file))
}

#[cfg(windows)]
fn shell_open(what: &std::ffi::OsStr) -> Result<(), OpenError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, what) = (wide("open".as_ref()), wide(what));
    let none = std::ptr::null();
    // SAFETY: both strings end in a zero and outlive the call; the other arguments may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            what.as_ptr(),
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

#[cfg(not(windows))]
fn shell_open(what: &std::ffi::OsStr) -> Result<(), OpenError> {
    run(Command::new(OPENER).arg(what))
}

#[cfg(not(windows))]
pub fn edit(file: &Path) -> Result<(), OpenError> {
    run(Command::new(OPENER).arg(file))
}

#[cfg(not(windows))]
const OPENER: &str = if cfg!(target_os = "macos") {
    "/usr/bin/open"
} else {
    "xdg-open"
};

fn run(command: &mut Command) -> Result<(), OpenError> {
    command.spawn().map(drop).map_err(|_| OpenError::Failed)
}
