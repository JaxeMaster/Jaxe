//! What a program started, and what that started in turn. Other programs with the same name are never among it.

use std::process::Child;

/// The process numbers of all that comes from this program. It may have ended, but not one between it and the others:
/// nothing leads to what that one started any more.
pub fn of(child: &Child) -> Vec<u32> {
    system::since(child).map_or_else(Vec::new, |since| {
        below(&system::programs(), (child.id(), since), system::started)
    })
}

/// `programs`: each one's number and the number of the one that started it. `started`: when it began, `None` when
/// that cannot be read. The number of a program that ended is given to a later one, so whatever is older than the
/// program it seems to come from belongs to somebody else.
fn below(
    programs: &[(u32, u32)],
    root: (u32, u64),
    started: impl Fn(u32) -> Option<u64>,
) -> Vec<u32> {
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&(parent, since)) = found.get(next) {
        next += 1;
        for &(id, _) in programs.iter().filter(|(_, by)| *by == parent) {
            if found.iter().any(|(known, _)| *known == id) {
                continue;
            }
            if let Some(at) = started(id).filter(|at| *at >= since) {
                found.push((id, at));
            }
        }
    }
    found.into_iter().skip(1).map(|(id, _)| id).collect()
}

#[cfg(windows)]
mod system {
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn programs() -> Vec<(u32, u32)> {
        let mut found = vec![];
        // SAFETY: the snapshot is closed once, and the entry has its size set as the calls need.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                found.push((entry.th32ProcessID, entry.th32ParentProcessID));
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        found
    }

    /// Its handle also works once it ended, and as long as it is open the number is no other program's.
    pub fn since(child: &Child) -> Option<u64> {
        time(child.as_raw_handle())
    }

    pub fn started(id: u32) -> Option<u64> {
        // SAFETY: the handle is checked before use and closed once.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if process.is_null() {
                return None;
            }
            let at = time(process);
            CloseHandle(process);
            at
        }
    }

    fn time(process: HANDLE) -> Option<u64> {
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the callers' handles are open, and the call only writes the four times.
        let read =
            unsafe { GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) };
        let at = u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime);
        (read != 0).then_some(at)
    }
}

/// For the tests: without times, and what a program started is only found while that runs.
#[cfg(not(windows))]
mod system {
    use std::process::{Child, Command};

    pub fn programs() -> Vec<(u32, u32)> {
        let output = Command::new("ps").args(["-axo", "pid=,ppid="]).output();
        let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let line = |line: &str| {
            let (id, parent) = line.trim().split_once(' ')?;
            Some((id.parse().ok()?, parent.trim().parse().ok()?))
        };
        text.unwrap_or_default().lines().filter_map(line).collect()
    }

    pub fn since(_: &Child) -> Option<u64> {
        started(0)
    }

    pub fn started(_: u32) -> Option<u64> {
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_comes_from_the_program_and_is_no_older_belongs_to_it() {
        // The benchmark is 10. It started 11, and that 12. 13 is of an earlier 10, 14 cannot be read.
        let programs = [
            (0, 0),
            (1, 0),
            (10, 1),
            (11, 10),
            (12, 11),
            (13, 10),
            (14, 10),
            (15, 14),
            // Another install's game with its own child, and the two of a circle.
            (20, 1),
            (21, 20),
            (30, 31),
            (31, 30),
        ];
        let started = |id| match id {
            13 => Some(99),
            14 => None,
            id => Some(100 + u64::from(id)),
        };
        assert_eq!(below(&programs, (10, 110), started), [11, 12]);
        assert_eq!(below(&programs, (20, 120), started), [21]);
        assert_eq!(below(&programs, (30, 130), started), [31]);
        assert!(below(&programs, (12, 112), started).is_empty());
    }
}
