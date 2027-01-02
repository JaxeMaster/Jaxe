//! A process the launcher follows: its own child, or a game that something else started.

use std::process::Child;
use std::time::SystemTime;

/// The engine's processes that are the game, by their command line: `run <the game's exe> --execute`. The same program
/// compiles shaders (`precompile`) and checks the graphics card.
pub fn is_game(command_line: &str) -> bool {
    let has = |word: &str| {
        let mut words = command_line.split_whitespace();
        words.any(|w| w.eq_ignore_ascii_case(word))
    };
    has("run") && !has("precompile")
}

pub enum Process {
    Own { child: Child, started: SystemTime },
    Other(Foreign),
}

/// How a process ended. A code is not always known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End(pub Option<i32>);

impl Process {
    pub fn id(&self) -> u32 {
        match self {
            Self::Own { child, .. } => child.id(),
            Self::Other(other) => other.id,
        }
    }

    /// `None` while it runs.
    pub fn end(&mut self) -> Option<End> {
        match self {
            Self::Own { child, .. } => match child.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some(End(status.code())),
                Err(_) => Some(End(None)),
            },
            Self::Other(other) => other.end(),
        }
    }

    pub fn started(&self) -> Option<SystemTime> {
        match self {
            Self::Own { started, .. } => Some(*started),
            Self::Other(other) => other.started(),
        }
    }
}

pub use system::{Foreign, command_line};

#[cfg(windows)]
mod system {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
    use windows_sys::Win32::Foundation::{FILETIME, UNICODE_STRING, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    use super::End;

    /// Since Windows 8.1. Unlike reading the process's memory it needs no right to do so.
    const COMMAND_LINE: PROCESSINFOCLASS = 60;

    pub struct Foreign {
        pub id: u32,
        /// Kept: with an open handle the number is not given to another process, and its exit code stays readable.
        handle: OwnedHandle,
    }

    impl Foreign {
        pub fn open(id: u32) -> Option<Self> {
            let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
            // SAFETY: the handle is checked, and closed by its owner.
            let handle = unsafe {
                let handle = OpenProcess(rights, 0, id);
                if handle.is_null() {
                    return None;
                }
                OwnedHandle::from_raw_handle(handle)
            };
            Some(Self { id, handle })
        }

        /// Query the image on the held handle. Arguments alone do not prove ownership.
        pub fn belongs_to(&self, root: &std::path::Path) -> bool {
            super::super::scope::image_of(&self.handle)
                .is_some_and(|image| super::super::scope::same_install(root, &image))
        }

        pub fn end(&self) -> Option<End> {
            let mut code = 0;
            // SAFETY: the handle is open, and the code is written to a variable of this function.
            unsafe {
                if WaitForSingleObject(self.handle.as_raw_handle(), 0) != WAIT_OBJECT_0 {
                    return None;
                }
                let known = GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) != 0;
                Some(End(known.then_some(code as i32)))
            }
        }

        pub fn started(&self) -> Option<SystemTime> {
            // SAFETY: four plain times are written to variables of this function.
            let made = unsafe {
                let mut times: [FILETIME; 4] = std::mem::zeroed();
                let [made, ended, kernel, user] = &mut times;
                let handle = self.handle.as_raw_handle();
                if GetProcessTimes(handle, made, ended, kernel, user) == 0 {
                    return None;
                }
                times[0]
            };
            // Steps of 100 ns since 1601.
            let ticks = u64::from(made.dwHighDateTime) << 32 | u64::from(made.dwLowDateTime);
            let since_1970 = ticks.checked_sub(116_444_736_000_000_000)?;
            Some(UNIX_EPOCH + Duration::from_nanos(since_1970 * 100))
        }
    }

    pub fn command_line(id: u32) -> Option<String> {
        let process = Foreign::open(id)?;
        let handle = process.handle.as_raw_handle();
        let mut size = 0;
        // SAFETY: without a buffer it only says how large one has to be.
        unsafe { NtQueryInformationProcess(handle, COMMAND_LINE, null_mut(), 0, &mut size) };
        if size == 0 {
            return None;
        }
        // Eight bytes each, for a structure that starts with pointers.
        let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
        let length = (buffer.len() * 8) as u32;
        // SAFETY: the buffer has the length it is said to have. When the call worked it starts with the string, whose
        // characters are in the same buffer.
        unsafe {
            let place = buffer.as_mut_ptr().cast();
            let got = NtQueryInformationProcess(handle, COMMAND_LINE, place, length, &mut size);
            if got < 0 {
                return None;
            }
            let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
            if text.Buffer.is_null() {
                return None;
            }
            let text = std::slice::from_raw_parts(text.Buffer, usize::from(text.Length / 2));
            Some(String::from_utf16_lossy(text))
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::process::Command;
    use std::time::SystemTime;

    use super::End;

    pub struct Foreign {
        pub id: u32,
        seen: SystemTime,
    }

    impl Foreign {
        pub fn open(id: u32) -> Option<Self> {
            let seen = SystemTime::now();
            command_line(id).map(|_| Self { id, seen })
        }

        pub fn end(&self) -> Option<End> {
            command_line(self.id).is_none().then_some(End(None))
        }

        pub fn started(&self) -> Option<SystemTime> {
            Some(self.seen)
        }
    }

    pub fn command_line(id: u32) -> Option<String> {
        let output = Command::new("ps")
            .args(["-ww", "-o", "args=", "-p", &id.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        // One that ended and was not collected yet only has its name, in brackets.
        (!text.is_empty() && !text.starts_with(['(', '<'])).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_run_is_the_game() {
        assert!(is_game(
            r#""C:\jaxe\bin\jaxe.exe" run "D:\Game\game.exe" --execute --console series-x --"#
        ));
        assert!(is_game("jaxe.exe RUN x"));
        for other in [
            r#""C:\jaxe\bin\jaxe.exe" precompile"#,
            "jaxe.exe gpu-probe",
            r"jaxe.exe precompile C:\run it\run",
            r"C:\run\jaxe.exe",
            "",
        ] {
            assert!(!is_game(other), "{other}");
        }
    }

    #[test]
    fn a_running_program_has_a_command_line_and_a_start() {
        let me = std::process::id();
        let line = command_line(me).unwrap();
        assert!(!line.is_empty());
        let foreign = Foreign::open(me).unwrap();
        assert!(foreign.end().is_none());
        assert!(foreign.started().unwrap() <= SystemTime::now());
        assert!(command_line(u32::MAX - 1).is_none());
    }
}
