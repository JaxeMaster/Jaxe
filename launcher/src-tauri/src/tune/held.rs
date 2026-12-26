//! Keeps the games of Tune and the benchmark from outliving the launcher: a job object of Windows, which ends what is in
//! it once its last handle closes, however the launcher ends. A game the player plays is never put into one.
//!
//! After `Job` in `launcher/src-tauri/src/tune.rs` of vicity's launcher (https://github.com/saka-at/vicity,
//! GPL-3.0-or-later).

use std::process::Child;

/// Empty when Windows gave none, and on other systems: the games are then ended as far as they can be found.
pub struct Job(#[cfg(windows)] windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    pub fn new() -> Self {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: a new job without a name, and a limit of the size that is passed. All zero is a valid limit.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Self(job);
            }
            let mut limit: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let limit = std::ptr::from_ref(&limit).cast();
            if SetInformationJobObject(job, JobObjectExtendedLimitInformation, limit, size) == 0 {
                // Without the limit it would hold the games and end none.
                windows_sys::Win32::Foundation::CloseHandle(job);
                return Self(std::ptr::null_mut());
            }
            Self(job)
        }
    }

    /// Puts a program into it, with all it starts from now on. Whether it is in.
    pub fn add(&self, child: &Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: the job is checked, and the child's handle is open as long as `child` lives.
        !self.0.is_null() && unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) != 0 }
    }

    /// Ends all that is in it.
    pub fn end(&self) {
        if !self.0.is_null() {
            // SAFETY: the job's own handle.
            unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1) };
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the job's own handle, closed once.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

#[cfg(not(windows))]
impl Job {
    pub fn new() -> Self {
        Self()
    }

    pub fn add(&self, _: &Child) -> bool {
        false
    }

    pub fn end(&self) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::process;
    use crate::tune::family;
    use std::process::Command;
    use std::time::Duration;

    /// Waits a moment, then starts another program and waits for that.
    fn game() -> Child {
        Command::new(process::system32("cmd.exe"))
            .args(["/c", "ping -n 2 127.0.0.1 >nul & ping -n 60 127.0.0.1 >nul"])
            .spawn()
            .unwrap()
    }

    /// Its number and that of what it started later.
    fn all(child: &Child) -> Vec<u32> {
        std::thread::sleep(Duration::from_secs(3));
        let started = family::of(child);
        assert!(!started.is_empty());
        [vec![child.id()], started].concat()
    }

    #[test]
    fn what_is_in_the_job_ends_with_its_last_handle_and_nothing_else_does() {
        // Another install's game.
        let mut stranger = game();
        let mut own = game();
        let job = Job::new();
        // Before it starts something, as a game does that starts again in its own place.
        assert!(job.add(&own));
        let (owns, strangers) = (all(&own), all(&stranger));
        assert!(!process::wait_gone(&owns[1..], Duration::ZERO));
        // As when the launcher is ended in the Task Manager: Windows closes its handles.
        drop(job);
        own.wait().unwrap();
        assert!(process::wait_gone(&owns, Duration::from_secs(10)));
        assert!(matches!(stranger.try_wait(), Ok(None)));
        assert!(!process::wait_gone(&strangers[1..], Duration::ZERO));
        process::end(&strangers);
        stranger.wait().unwrap();
    }
}
