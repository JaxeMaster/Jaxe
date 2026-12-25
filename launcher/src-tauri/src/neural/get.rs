//! Packages the player asks for, with what the player is told about them.

use std::path::Path;

use crate::process;
use crate::text;
use crate::ui::{Done, Kind, Ui};

use super::Kit;
use super::bits::Bits;
use super::packages::Id;

/// `Invoke-AmdNrPackageDownload`: a new copy of the package. AMD-NR Launcher is opened instead when it is there; `open`
/// also does so after its download.
pub fn package(kit: &Kit, ui: &dyn Ui, id: Id, open: bool) -> Done<bool> {
    if (kit.is_running)(&process::ENGINES) {
        ui.say(Kind::Warning, vec![text!("neural.closeGame")]);
        return Ok(false);
    }
    let was_there = id == Id::Launcher && kit.has_launcher();
    if was_there {
        kit.update(ui, &Bits, id)?;
    } else if kit.request(ui, &Bits, id)? {
        let version = kit.package(id).file.version;
        let done = match id {
            Id::Suite => text!("neural.done.suite", version),
            Id::Mochi => text!("neural.done.mochi", version),
            Id::Xess => text!("neural.done.xess"),
            Id::Launcher => text!("neural.done.launcher"),
            Id::Anr => text!("neural.anrReady"),
        };
        ui.toast("E73E", done);
    } else {
        ui.check()?;
        let failed = match id {
            Id::Suite => text!("neural.failed.suite"),
            Id::Mochi => text!("neural.failed.mochi"),
            Id::Xess => text!("neural.failed.xess"),
            Id::Launcher => text!("neural.failed.launcher"),
            Id::Anr => text!("neural.anrFailed"),
        };
        ui.say(Kind::Warning, vec![failed]);
        return Ok(false);
    }
    if id == Id::Launcher && (was_there || open) {
        ui.check()?;
        if let Err(error) = run(&kit.amdnr.join("AMDNR-Launcher.exe"), &kit.amdnr) {
            ui.say(Kind::Warning, vec![text!("neural.notOpened", &error)]);
            return Ok(false);
        }
    }
    Ok(true)
}

/// Starts a program as a double-click does, which also asks for administrator rights when it wants them.
#[cfg(windows)]
fn run(program: &Path, folder: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open".as_ref()), wide(program.as_os_str()));
    let folder = wide(folder.as_os_str());
    // SAFETY: the texts end in a zero and outlive the call; the other arguments may be null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            folder.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    // Above 32 is success; the value is not a real handle.
    match result as usize {
        33.. => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(not(windows))]
fn run(program: &Path, folder: &Path) -> std::io::Result<()> {
    super::models::allow(program);
    process::hidden(program)
        .current_dir(folder)
        .spawn()
        .map(drop)
}
