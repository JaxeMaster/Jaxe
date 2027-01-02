//! `Get-OptiFileUsers`: which programs have a file open, as Windows knows it.

use std::path::Path;

/// `name (PID 123)` for each. Empty when Windows cannot say.
#[cfg(windows)]
pub fn of(path: &Path) -> Vec<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::RestartManager::{
        CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
        RmStartSession,
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut session = 0;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    // SAFETY: the key has the length the call needs.
    if unsafe { RmStartSession(&mut session, 0, key.as_mut_ptr()) } != ERROR_SUCCESS {
        return vec![];
    }
    let list = || {
        let names = [path.as_ptr()];
        let none = std::ptr::null();
        // SAFETY: one zero-terminated path; the other lists are empty.
        let result = unsafe {
            RmRegisterResources(session, 1, names.as_ptr(), 0, none, 0, std::ptr::null())
        };
        if result != ERROR_SUCCESS {
            return None;
        }
        let mut count = 4;
        loop {
            // SAFETY: all zeros is a valid value of this plain struct.
            let mut users: Vec<RM_PROCESS_INFO> =
                vec![unsafe { std::mem::zeroed() }; count as usize];
            let (mut needed, mut reasons) = (0, 0);
            // SAFETY: `count` is the length of `users`.
            let result = unsafe {
                RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    users.as_mut_ptr(),
                    &mut reasons,
                )
            };
            match result {
                ERROR_SUCCESS => {
                    users.truncate(count as usize);
                    return Some(users);
                }
                ERROR_MORE_DATA if needed as usize > users.len() => count = needed,
                _ => return None,
            }
        }
    };
    let users = list().unwrap_or_default();
    // SAFETY: the session was started above and is ended once.
    unsafe { RmEndSession(session) };
    let name = |user: &RM_PROCESS_INFO| {
        let end = user.strAppName.iter().position(|c| *c == 0);
        let name = &user.strAppName[..end.unwrap_or(user.strAppName.len())];
        let id = user.Process.dwProcessId;
        format!("{} (PID {id})", String::from_utf16_lossy(name))
    };
    users.iter().map(name).collect()
}

#[cfg(not(windows))]
pub fn of(_: &Path) -> Vec<String> {
    vec![]
}
