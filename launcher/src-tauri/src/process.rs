//! Other programs: the engine, and the few tools of Windows the launcher starts.

#[cfg(all(test, windows))]
pub mod stand_in;

use std::io;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The engine's programs.
pub const ENGINES: [&str; 2] = ["jaxe.exe", "jaxe-rx6000.exe"];
/// Everything of the engine that can have the install's files open, those of earlier releases included.
pub const ALL_ENGINES: [&str; 4] = [
    "jaxe.exe",
    "jaxe-rx6000.exe",
    "jaxe-rx6000-auto.exe",
    "jaxe-irradiance-limit.exe",
];
/// How long the launcher's own check of the graphics card may run on. It takes about a second.
const GPU_CHECK_ENDS: Duration = Duration::from_secs(3);

/// A command that opens no console window.
pub fn hidden(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        command.creation_flags(0x0800_0000);
    }
    command
}

/// A program of Windows by its full path: a bare name would first be looked for beside this program.
pub fn system32(name: &str) -> std::path::PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join("System32").join(name)
}

/// The launcher's own GPU check, `$barPid`: it runs the engine too, and is not the game.
static GPU_CHECK: Mutex<Option<u32>> = Mutex::new(None);

fn own_check() -> MutexGuard<'static, Option<u32>> {
    GPU_CHECK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts the GPU check. `running` waits meanwhile, so it never sees the process before its number is known.
pub fn start_gpu_check(spawn: impl FnOnce() -> io::Result<Child>) -> io::Result<Child> {
    let mut own = own_check();
    let child = spawn()?;
    *own = Some(child.id());
    Ok(child)
}

/// To be called while the check's `Child` is still kept: until then its number is no other program's.
pub fn gpu_check_ended() {
    *own_check() = None;
}

/// The GPU check that runs now.
pub fn gpu_check() -> Option<u32> {
    *own_check()
}

/// Other short runs of the engine that are not the game, such as `jaxe.exe nv-profile`.
#[derive(Default)]
struct Helpers {
    ids: Vec<u32>,
    /// One is being started by Windows itself, which asks the player first and gives its number only afterwards.
    /// These are all the processes there were before: what comes on top until the number is known is not counted.
    before: Option<Vec<u32>>,
}

static HELPERS: Mutex<Helpers> = Mutex::new(Helpers {
    ids: vec![],
    before: None,
});

fn helpers() -> MutexGuard<'static, Helpers> {
    HELPERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a helper. `running` waits meanwhile, as for the GPU check. `helper_ended` takes it out again.
pub fn start_helper(spawn: impl FnOnce() -> io::Result<Child>) -> io::Result<Child> {
    let mut own = helpers();
    let child = spawn()?;
    own.ids.push(child.id());
    Ok(child)
}

/// To be called while the helper's `Child` or handle is still kept: until then its number is no other program's.
pub fn helper_ended(id: u32) {
    helpers().ids.retain(|own| *own != id);
}

/// The helpers that run now.
#[cfg(test)]
pub fn helper_ids() -> Vec<u32> {
    helpers().ids.clone()
}

/// For tests that look at the helpers, which the whole program shares: one of them at a time.
#[cfg(test)]
pub fn helper_tests() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A helper that Windows starts as administrator. That can take as long as the player looks at Windows' question,
/// so `running` does not wait for it: until this is dropped, it counts no program that was not there before.
#[cfg(any(windows, test))]
pub struct Expected(());

/// One at a time, which jobs see to.
#[cfg(any(windows, test))]
pub fn expect_helper() -> Expected {
    let before = list().into_iter().map(|(id, _)| id).collect();
    helpers().before = Some(before);
    Expected(())
}

#[cfg(any(windows, test))]
impl Expected {
    /// It runs, with this number.
    pub fn started(self, id: u32) {
        // In one step with the end of the wait, which `drop` is.
        let mut own = helpers();
        own.ids.push(id);
        own.before = None;
    }
}

#[cfg(any(windows, test))]
impl Drop for Expected {
    fn drop(&mut self) {
        helpers().before = None;
    }
}

/// The process numbers of running programs with one of these file names, without the launcher's own GPU check and
/// its other helpers.
pub fn running(names: &[&str]) -> Vec<u32> {
    let own = own_check();
    let helpers = helpers();
    let known = |id: &u32| helpers.before.as_ref().is_none_or(|all| all.contains(id));
    list()
        .into_iter()
        .filter(|(id, name)| {
            Some(*id) != *own
                && !helpers.ids.contains(id)
                && known(id)
                && names.iter().any(|n| n.eq_ignore_ascii_case(name))
        })
        .map(|(id, _)| id)
        .collect()
}

/// Whether none of these programs has the install's files open. Waits for the launcher's own GPU check and helpers,
/// which have.
pub fn none_runs(names: &[&str]) -> bool {
    let mut own: Vec<u32> = gpu_check().into_iter().collect();
    own.extend(helpers().ids.iter().copied());
    running(names).is_empty() && wait_gone(&own, GPU_CHECK_ENDS)
}

pub fn engine_running() -> bool {
    // A game that is played, or the stand-in of another test, must not decide how a test ends.
    if cfg!(all(test, windows)) {
        return false;
    }
    !running(&ENGINES).is_empty()
}

/// Whether the processes are gone, after waiting for it at most this long.
pub fn wait_gone(ids: &[u32], limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        if !list().iter().any(|(id, _)| ids.contains(id)) {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(windows)]
fn list() -> Vec<(u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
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
            let name = &entry.szExeFile;
            let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            found.push((entry.th32ProcessID, String::from_utf16_lossy(&name[..end])));
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

#[cfg(not(windows))]
fn list() -> Vec<(u32, String)> {
    let output = Command::new("ps")
        .args(["-axo", "pid=,stat=,args="])
        .output();
    let text = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let line = |line: &str| {
        let (id, rest) = line.trim().split_once(' ')?;
        let (state, args) = rest.trim_start().split_once(' ')?;
        // It has ended, and only its parent has not asked how.
        if state.starts_with('Z') {
            return None;
        }
        // The first word that is one of the engines, for a script that stands in for it.
        let mut names = args.split_whitespace().filter_map(|a| a.rsplit('/').next());
        let first = names.clone().next()?;
        let name = names.find(|n| ENGINES.contains(n)).unwrap_or(first);
        Some((id.parse().ok()?, name.to_owned()))
    };
    text.unwrap_or_default().lines().filter_map(line).collect()
}

/// Ends processes at once, as `Stop-Process -Force`.
#[cfg(windows)]
pub fn end(ids: &[u32]) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    for id in ids {
        // SAFETY: the handle is checked before use and closed once.
        unsafe {
            let process = OpenProcess(PROCESS_TERMINATE, 0, *id);
            if !process.is_null() {
                TerminateProcess(process, 1);
                CloseHandle(process);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn end(ids: &[u32]) {
    for id in ids {
        let _ = Command::new("kill").args(["-9", &id.to_string()]).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_seen_while_it_runs() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_str().unwrap();
        // ps cuts nothing off with -ww only; the process number is what counts.
        let ids: Vec<u32> = list().into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&std::process::id()), "{name}");
        assert!(running(&["no-such-program.exe"]).is_empty());
        assert!(wait_gone(&[u32::MAX - 1], Duration::ZERO));
        assert!(!wait_gone(&[std::process::id()], Duration::ZERO));
    }

    /// A program that runs for a while and is ended by the test.
    fn waiting() -> Child {
        let mut command = if cfg!(windows) {
            let mut ping = hidden(&system32("ping.exe"));
            ping.args(["-n", "60", "127.0.0.1"]);
            ping
        } else {
            let mut sleep = Command::new("sleep");
            sleep.arg("60");
            sleep
        };
        command.stdout(std::process::Stdio::null());
        command.spawn().unwrap()
    }

    const WAITING: &str = if cfg!(windows) { "ping.exe" } else { "sleep" };

    #[test]
    fn a_helper_of_the_launcher_is_no_running_program_until_it_is_let_go() {
        let _one = helper_tests();
        let mut child = start_helper(|| Ok(waiting())).unwrap();
        let id = child.id();
        assert!(!wait_gone(&[id], Duration::ZERO));
        assert!(!running(&[WAITING]).contains(&id));
        helper_ended(id);
        assert!(
            running(&[WAITING]).contains(&id),
            "counted without the list"
        );
        end(&[id]);
        child.wait().unwrap();
    }

    #[test]
    fn a_helper_that_windows_starts_is_not_seen_before_its_number_is_known() {
        let _one = helper_tests();
        let expected = expect_helper();
        let mut child = waiting();
        let id = child.id();
        // As after Windows' question: it runs, and the launcher does not know its number yet.
        assert!(!running(&[WAITING]).contains(&id));
        expected.started(id);
        assert!(!running(&[WAITING]).contains(&id));
        helper_ended(id);
        assert!(running(&[WAITING]).contains(&id));
        end(&[id]);
        child.wait().unwrap();

        // The player said no: what starts later counts again.
        drop(expect_helper());
        let mut child = waiting();
        assert!(running(&[WAITING]).contains(&child.id()));
        end(&[child.id()]);
        child.wait().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_ended_is_gone_before_anybody_asks_how() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!wait_gone(&[child.id()], Duration::ZERO));
        end(&[child.id()]);
        assert!(wait_gone(&[child.id()], Duration::from_secs(5)));
        child.wait().unwrap();
    }
}
