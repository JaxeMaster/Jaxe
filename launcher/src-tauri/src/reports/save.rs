//! *Save Logs*, and the logs of old starts that go.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::export::{Export, SHARE_LIMIT, export};
use super::headline::Session;
use super::{bundle, name_of, pattern, say};
use crate::ctx::Ctx;
use crate::files::is_link;
use crate::text;
use crate::ui::{Done, Ui};

/// `Save-Logs`. `session`: the one a question was about, when another game has started since.
pub fn save(ctx: &Ctx, ui: &dyn Ui, session: Option<&Session>) -> Done {
    ui.step(text!("reports.packing"), None);
    let settings = ctx.settings();
    let saved = desktop(ctx).and_then(|desktop| {
        export(&bundle(ctx, &settings), &desktop, session, &|| {
            ui.cancelled()
        })
    });
    ui.check()?;
    let Export {
        full,
        full_size,
        share,
    } = match saved {
        Ok(Some(export)) => export,
        Ok(None) => {
            say(ui, true, vec![text!("reports.noLogs")]);
            return Ok(());
        }
        Err(_) => return Err(text!("reports.saveFailed").into()),
    };
    let name = name_of(&full);
    let (chosen, lines) = match &share {
        Some((share, size)) => {
            let kilobytes = size.div_ceil(1024).max(1);
            let lines = vec![
                text!("reports.attachShare", &kilobytes),
                text!("reports.file", &name_of(share)),
                text!("reports.keepFull"),
                text!("reports.file", &name),
            ];
            (share, lines)
        }
        None if full_size > SHARE_LIMIT => {
            let lines = vec![
                text!("reports.savedFull"),
                text!("reports.file", &name),
                text!("reports.noShare"),
            ];
            (&full, lines)
        }
        None => (
            &full,
            vec![text!("reports.saved"), text!("reports.file", &name)],
        ),
    };
    say(ui, true, lines);
    if !ui.cancelled() {
        show_file(chosen);
    }
    Ok(())
}

/// The player's desktop, wherever Windows or OneDrive keeps it.
#[cfg(all(windows, not(test)))]
fn desktop(_: &Ctx) -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath};
    let mut path = std::ptr::null_mut();
    // SAFETY: on success the text ends in a zero. It is freed once, as the call wants also after a failure.
    let folder = unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut path);
        let folder = (result >= 0 && !path.is_null()).then(|| {
            let length = (0..).take_while(|i| *path.add(*i) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
                path, length,
            )))
        });
        CoTaskMemFree(path.cast());
        folder
    };
    folder.ok_or_else(|| std::io::ErrorKind::NotFound.into())
}

/// Elsewhere a folder inside the sample install, and in tests too: they must not fill a real desktop.
#[cfg(any(not(windows), test))]
fn desktop(ctx: &Ctx) -> std::io::Result<PathBuf> {
    let folder = ctx.install.root.join("Desktop");
    fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Shows the file in Explorer.
#[cfg(all(windows, not(test)))]
fn show_file(file: &Path) {
    use std::os::windows::process::CommandExt;
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    // Explorer reads its command line itself and wants the quotes only around the path, which can have none.
    let _ = std::process::Command::new(Path::new(&windows).join("explorer.exe"))
        .raw_arg(format!("/select,\"{}\"", file.display()))
        .spawn();
}

#[cfg(any(not(windows), test))]
fn show_file(_: &Path) {}

/// `Remove-OldRunLogs`: every start leaves some files. The newest `keep` starts stay and the files of older ones go
/// together. Anything else stays, and so does a file that is still in use.
pub fn remove_old(logs: &Path, keep: usize) {
    static RUN: LazyLock<Regex> =
        pattern!(r"^(?:run-([0-9]{8}-[0-9]{6})\.log(?:\.err)?|settings-([0-9]{8}-[0-9]{6})\.txt)$");
    static SETTINGS: LazyLock<Regex> = pattern!(r"^launcher-([0-9]{8}-[0-9]{6})\.jaxe\.ini$");
    if is_link(logs) {
        return;
    }
    let mut starts: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for (folder, pattern) in [(logs.to_owned(), &RUN), (logs.join("launcher"), &SETTINGS)] {
        if is_link(&folder) {
            continue;
        }
        for file in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let stamp = pattern
                .captures(&name)
                .and_then(|c| c.iter().skip(1).flatten().next());
            if let Some(stamp) = stamp
                && !file.path().is_dir()
            {
                starts
                    .entry(stamp.as_str().to_owned())
                    .or_default()
                    .push(file.path());
            }
        }
    }
    for file in starts.into_values().rev().skip(keep).flatten() {
        let _ = fs::remove_file(file);
    }
}
