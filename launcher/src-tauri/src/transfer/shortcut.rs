//! `New-DesktopShortcut`: `jaxe.lnk` on the desktop, with jaxe's icon.

#[cfg(windows)]
use std::path::Path;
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

/// The packaged CMD, or the script in a source checkout.
fn link(install: &Install) -> Link {
    let root = &install.root;
    let starter = root.join("jaxe Launcher.cmd");
    let (target, arguments) = if starter.is_file() {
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
    if made && is_due(ctx) {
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
    if cfg!(test) || TRIED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(settings) = ctx.store.current() else {
        return;
    };
    let due = !settings.is("Shortcut", "Made");
    if !TRIED.swap(true, Ordering::Relaxed) {
        let ctx = ctx.clone();
        thread::spawn(move || {
            let link = link(&ctx.install);
            if !due && !link.target.ends_with("jaxe Launcher.cmd") {
                return;
            }
            if automatic(&link, due) && due {
                let _ = ctx.change(&[("Shortcut", "Made")]);
            }
        });
    }
}

#[cfg(windows)]
fn write(link: &Link) -> bool {
    with_com(|| save(link, &file()?)).is_some()
}

#[cfg(windows)]
fn automatic(link: &Link, due: bool) -> bool {
    with_com(|| make_at(link, &file()?, due)).unwrap_or(false)
}

/// Only repair a stock shortcut to this install's old starter, even when that starter is gone.
#[cfg(windows)]
fn make_at(link: &Link, file: &Path, due: bool) -> windows::core::Result<bool> {
    if file.exists() {
        if !link.target.ends_with("jaxe Launcher.cmd")
            || !matches_link(file, &link.folder, "jaxe Launcher.exe")?
        {
            return Ok(false);
        }
    } else if !due {
        return Ok(false);
    }
    save(link, file)?;
    Ok(true)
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
fn matches_link(file: &Path, root: &Path, starter: &str) -> windows::core::Result<bool> {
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
        let mut target = [0u16; 1024];
        let mut description = [0u16; 256];
        let mut arguments = [0u16; 256];
        shell.GetWorkingDirectory(&mut folder)?;
        shell.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        shell.GetDescription(&mut description)?;
        shell.GetArguments(&mut arguments)?;
        let value = |buf: &[u16]| {
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        };
        let expected = root.join(starter);
        Ok(
            value(&target).eq_ignore_ascii_case(&expected.to_string_lossy())
                && value(&folder).eq_ignore_ascii_case(&root.to_string_lossy())
                && value(&description).eq_ignore_ascii_case("jaxe launcher")
                && arguments[0] == 0,
        )
    }
}

#[cfg(not(windows))]
fn automatic(_: &Link, _: bool) -> bool {
    false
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
    fn packaged_shortcuts_use_the_cmd_and_source_checkouts_use_powershell() {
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

        t.file("jaxe/jaxe Launcher.exe", "old");
        assert_eq!(link(&t.ctx.install), old);
        let starter = t.file("jaxe/jaxe Launcher.cmd", "");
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
    fn only_a_stock_shortcut_of_this_install_is_repaired_even_after_made() {
        let t = testing::ctx("shortcut-read");
        let file = t.file("made/x.txt", "").with_file_name("jaxe.lnk");
        t.file("jaxe/jaxe Launcher.cmd", "");
        let new = link(&t.ctx.install);
        let once = |due| with_com(|| make_at(&new, &file, due)).unwrap();
        assert!(!once(false));
        assert!(!file.exists());
        assert!(once(true));
        assert!(!once(true));

        let mut old = link(&t.ctx.install);
        old.target = old.folder.join("jaxe Launcher.exe");
        let save_old = |link: &Link| with_com(|| save(link, &file)).unwrap();
        old.arguments = "-NoGui".into();
        save_old(&old);
        assert!(!once(true));
        old.arguments.clear();
        let other = t.file("other/jaxe.ps1", "");
        let own = old.folder.clone();
        old.folder = other.parent().unwrap().to_owned();
        save_old(&old);
        assert!(!once(true));
        old.folder = own;
        save_old(&old);
        assert!(once(false));
        assert!(!once(false));
        assert!(with_com(|| matches_link(&file, &new.folder, "jaxe Launcher.cmd")).unwrap());
    }
}
