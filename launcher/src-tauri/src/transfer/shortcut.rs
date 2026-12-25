//! `New-DesktopShortcut`: `jaxe.lnk` on the desktop, with jaxe's icon.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crate::ctx::Ctx;
use crate::install::Install;
use crate::process;

#[derive(Debug, PartialEq, Eq)]
struct Link {
    target: PathBuf,
    arguments: String,
    folder: PathBuf,
    icon: PathBuf,
}

/// The program when the folder has it (the shortcut then opens a program, not PowerShell).
fn link(install: &Install) -> Link {
    let root = &install.root;
    let starter = root.join("jaxe Launcher.exe");
    let (target, arguments) = if starter.exists() {
        (starter, String::new())
    } else {
        let script = root.join("jaxe.ps1");
        let arguments = format!(
            "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"{}\"",
            script.display()
        );
        let powershell = process::system32(r"WindowsPowerShell\v1.0\powershell.exe");
        (powershell, arguments)
    };
    Link {
        target,
        arguments,
        folder: root.clone(),
        icon: root.join("jaxe.ico"),
    }
}

/// Makes or renews it. False when it could not be written.
pub fn make(ctx: &Ctx) -> bool {
    let made = write(&link(&ctx.install));
    if made {
        // Without it the next start makes the shortcut again, which does no harm.
        let _ = ctx.change(&[("Shortcut", "Made")]);
    }
    made
}

/// Once per install, after its settings are there: deleting the shortcut is respected.
pub fn make_once(ctx: &Arc<Ctx>) {
    static TRIED: AtomicBool = AtomicBool::new(false);
    let is_due = ctx.store.exists() && !ctx.settings().is("Shortcut", "Made");
    if is_due && !TRIED.swap(true, Ordering::Relaxed) {
        let ctx = ctx.clone();
        thread::spawn(move || make(&ctx));
    }
}

#[cfg(windows)]
fn write(link: &Link) -> bool {
    thread::scope(|scope| {
        // A thread of its own: COM is set up for it alone.
        let work = scope.spawn(|| save(link).is_ok());
        work.join().unwrap_or(false)
    })
}

#[cfg(windows)]
fn save(link: &Link) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, IPersistFile,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
    };
    use windows::core::{HSTRING, Interface};

    // SAFETY: COM is set up for this thread before the first object is made, and taken down after the closure has
    // dropped the last one. The shell's text is copied before it is freed, once.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let desktop = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)?;
            let path = desktop.to_hstring();
            CoTaskMemFree(Some(desktop.0.cast()));
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            shell.SetPath(&HSTRING::from(link.target.as_path()))?;
            shell.SetArguments(&HSTRING::from(&link.arguments))?;
            shell.SetWorkingDirectory(&HSTRING::from(link.folder.as_path()))?;
            shell.SetIconLocation(&HSTRING::from(link.icon.as_path()), 0)?;
            shell.SetDescription(&HSTRING::from("jaxe launcher"))?;
            let file = PathBuf::from(path.to_os_string()).join("jaxe.lnk");
            let saver: IPersistFile = shell.cast()?;
            saver.Save(&HSTRING::from(file.as_path()), true)
        })();
        CoUninitialize();
        result
    }
}

#[cfg(not(windows))]
fn write(_: &Link) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn a_folder_with_the_program_gets_a_shortcut_to_it_and_one_without_to_powershell() {
        let t = testing::ctx("shortcut");
        let root = t.ctx.install.root.clone();
        let old = link(&t.ctx.install);
        assert!(
            old.target
                .ends_with(r"WindowsPowerShell\v1.0\powershell.exe")
        );
        let script = root.join("jaxe.ps1");
        assert!(
            old.arguments
                .ends_with(&format!("-File \"{}\"", script.display()))
        );

        let starter = t.file("jaxe/jaxe Launcher.exe", "");
        let new = link(&t.ctx.install);
        assert_eq!(
            new,
            Link {
                target: starter,
                arguments: String::new(),
                folder: root.clone(),
                icon: root.join("jaxe.ico"),
            }
        );
    }
}
