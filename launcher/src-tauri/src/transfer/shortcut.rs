//! `New-DesktopShortcut`: `jaxe.lnk` on the desktop, with jaxe's icon.

use std::path::{Path, PathBuf};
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

/// Whether the shortcut that is there opens another install that still exists. Only the player replaces that one, with
/// the tool.
fn is_anothers(folder: Option<&Path>, own: &Path) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    folder.is_some_and(|folder| folder.join("jaxe.ps1").is_file() && real(folder) != real(own))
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

/// Whether the install never made one. A file that cannot be read may say that it did.
fn is_due(ctx: &Ctx) -> bool {
    let now = ctx.store.current();
    now.is_ok_and(|settings| !settings.is("Shortcut", "Made"))
}

/// Once per install, after its settings are there: deleting the shortcut is respected.
pub fn make_once(ctx: &Arc<Ctx>) {
    static TRIED: AtomicBool = AtomicBool::new(false);
    if is_due(ctx) && !TRIED.swap(true, Ordering::Relaxed) {
        let ctx = ctx.clone();
        thread::spawn(move || {
            if is_anothers(folder_now().as_deref(), &ctx.install.root) {
                let _ = ctx.change(&[("Shortcut", "Made")]);
            } else {
                make(&ctx);
            }
        });
    }
}

#[cfg(windows)]
fn write(link: &Link) -> bool {
    with_com(|| save(link, &file()?)).is_some()
}

/// The folder the shortcut on the desktop opens its program in: the install it belongs to.
#[cfg(windows)]
fn folder_now() -> Option<PathBuf> {
    with_com(|| folder_of(&file()?))
}

/// On a thread of its own: COM is set up for it alone.
#[cfg(windows)]
fn with_com<T: Send>(work: impl FnOnce() -> windows::core::Result<T> + Send) -> Option<T> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    thread::scope(|scope| {
        let work = scope.spawn(|| {
            // SAFETY: COM is taken down after `work` has dropped its last object, and only when it was set up.
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
                let result = work();
                CoUninitialize();
                result.ok()
            }
        });
        work.join().ok().flatten()
    })
}

#[cfg(windows)]
fn file() -> windows::core::Result<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: the shell's text is copied before it is freed, once.
    unsafe {
        let desktop = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)?;
        let path = PathBuf::from(desktop.to_hstring().to_os_string());
        CoTaskMemFree(Some(desktop.0.cast()));
        Ok(path.join("jaxe.lnk"))
    }
}

#[cfg(windows)]
fn save(link: &Link, file: &Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    // SAFETY: `with_com` has set COM up for this thread.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(&HSTRING::from(link.target.as_path()))?;
        shell.SetArguments(&HSTRING::from(&link.arguments))?;
        shell.SetWorkingDirectory(&HSTRING::from(link.folder.as_path()))?;
        shell.SetIconLocation(&HSTRING::from(link.icon.as_path()), 0)?;
        shell.SetDescription(&HSTRING::from("jaxe launcher"))?;
        let saver: IPersistFile = shell.cast()?;
        saver.Save(&HSTRING::from(file), true)
    }
}

#[cfg(windows)]
fn folder_of(file: &Path) -> windows::core::Result<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    // SAFETY: `with_com` has set COM up for this thread, and the buffer is as long as the call is told.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let loader: IPersistFile = shell.cast()?;
        loader.Load(&HSTRING::from(file), STGM_READ)?;
        let mut folder = [0u16; 1024];
        shell.GetWorkingDirectory(&mut folder)?;
        let end = folder.iter().position(|c| *c == 0).unwrap_or(folder.len());
        Ok(PathBuf::from(String::from_utf16_lossy(&folder[..end])))
    }
}

#[cfg(not(windows))]
fn folder_now() -> Option<PathBuf> {
    None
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

    #[test]
    fn a_shortcut_to_another_install_stays_unless_that_one_is_gone() {
        let t = testing::ctx("shortcut-other");
        let own = t.ctx.install.root.clone();
        t.file("jaxe/jaxe.ps1", "");
        let other = t.file("other/jaxe.ps1", "");
        let other = other.parent().unwrap();
        assert!(is_anothers(Some(other), &own));
        assert!(!is_anothers(Some(&own), &own));
        assert!(!is_anothers(None, &own));
        std::fs::remove_file(other.join("jaxe.ps1")).unwrap();
        assert!(!is_anothers(Some(other), &own));
    }

    #[test]
    fn a_locked_file_does_not_bring_a_deleted_shortcut_back() {
        let t = testing::ctx("shortcut-locked");
        let ini = t.file("jaxe/jaxe.ini", "Shortcut=Made\r\n");
        let locked = testing::unreadable(&ini);
        assert!(!is_due(&t.ctx));
        drop(locked);
        assert!(!is_due(&t.ctx));
        t.file("jaxe/jaxe.ini", "Theme=Red\r\n");
        assert!(is_due(&t.ctx));
        std::fs::remove_file(ini).unwrap();
        assert!(!is_due(&t.ctx), "the first start makes the file first");
    }

    /// In a folder of its own, never on the desktop.
    #[cfg(windows)]
    #[test]
    fn the_folder_of_a_shortcut_is_read_back() {
        let t = testing::ctx("shortcut-read");
        let link = link(&t.ctx.install);
        let file = t.file("made/x.txt", "").with_file_name("jaxe.lnk");
        assert!(with_com(|| folder_of(&file)).is_none());
        with_com(|| save(&link, &file)).expect("the shortcut");
        assert_eq!(with_com(|| folder_of(&file)), Some(link.folder));
    }
}
