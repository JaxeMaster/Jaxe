//! The updated launcher tells the one that started it that its window is up; until then the update can be taken back.
//! `JAXE_LAUNCHER_READY` names a Windows event for it, as the PowerShell launcher does. Elsewhere, where only
//! development happens, it names a file.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

pub const VARIABLE: &str = "JAXE_LAUNCHER_READY";

/// A new name, with 32 digits as a GUID has.
fn new_name() -> String {
    let number = || RandomState::new().hash_one(VARIABLE);
    format!(r"Local\JaxeReady-{:016x}{:016x}", number(), number())
}

/// Whether a launcher waits for this one, which it does when it started this one in its own place.
pub fn is_awaited() -> bool {
    std::env::var_os(VARIABLE).is_some_and(|name| !name.is_empty())
}

/// The name this launcher was started with, once: on Windows, the programs it starts do not inherit it.
pub fn asked() -> Option<String> {
    let name = std::env::var(VARIABLE).ok()?;
    // SAFETY: always safe on Windows. Elsewhere other threads could be reading the environment, so it stays.
    #[cfg(windows)]
    unsafe {
        std::env::remove_var(VARIABLE)
    };
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^Local\\JaxeReady-[a-f0-9]{32}$").expect("valid"));
    NAME.is_match(&name).then_some(name)
}

#[cfg(windows)]
mod signal {
    use super::*;
    use std::ptr::null;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    pub struct Ready {
        pub name: String,
        event: HANDLE,
    }

    impl Ready {
        pub fn new() -> io::Result<Self> {
            let name = new_name();
            // SAFETY: the name ends in a zero and outlives the call.
            let event = unsafe { CreateEventW(null(), 1, 0, wide(&name).as_ptr()) };
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { name, event })
        }

        /// Whether the other launcher answered, after waiting for it at most this long.
        pub fn wait(&self, limit: Duration) -> bool {
            // SAFETY: the event is open as long as `self`.
            unsafe { WaitForSingleObject(self.event, limit.as_millis() as u32) == WAIT_OBJECT_0 }
        }
    }

    impl Drop for Ready {
        fn drop(&mut self) {
            // SAFETY: closed once.
            unsafe { CloseHandle(self.event) };
        }
    }

    /// `false` when nobody waits for it any more.
    pub fn answer(name: &str) -> bool {
        // SAFETY: the name ends in a zero and outlives the call; the handle is checked and closed once.
        unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, wide(name).as_ptr());
            if event.is_null() {
                return false;
            }
            let set = SetEvent(event);
            CloseHandle(event);
            set != 0
        }
    }
}

#[cfg(not(windows))]
mod signal {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn file(name: &str) -> PathBuf {
        std::env::temp_dir().join(name.replace('\\', "-"))
    }

    pub struct Ready {
        pub name: String,
    }

    impl Ready {
        pub fn new() -> io::Result<Self> {
            let name = new_name();
            fs::write(file(&name), "")?;
            Ok(Self { name })
        }

        pub fn wait(&self, limit: Duration) -> bool {
            std::thread::sleep(limit);
            fs::metadata(file(&self.name)).is_ok_and(|file| file.len() > 0)
        }
    }

    impl Drop for Ready {
        fn drop(&mut self) {
            let _ = fs::remove_file(file(&self.name));
        }
    }

    pub fn answer(name: &str) -> bool {
        file(name).is_file() && fs::write(file(name), "ready").is_ok()
    }
}

pub use signal::{Ready, answer};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_arrives_and_nobody_answers_a_launcher_that_gave_up() {
        let ready = Ready::new().unwrap();
        let other = Ready::new().unwrap();
        assert_ne!(ready.name, other.name);
        assert!(!ready.wait(Duration::ZERO));
        assert!(answer(&ready.name));
        assert!(ready.wait(Duration::ZERO));
        assert!(!other.wait(Duration::ZERO));
        let name = ready.name.clone();
        drop(ready);
        assert!(!answer(&name));
    }
}
