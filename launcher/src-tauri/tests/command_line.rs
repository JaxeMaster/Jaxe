//! The command line as a player types it: the real program, started by `cmd`, on a made-up install. A release build is a
//! program with windows, which `cmd` starts differently from a debug build, so the tests use a copy that is one too.
#![cfg(windows)]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// A console of its own that nobody sees, for `cmd` and what it starts.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const LEVELS: &str = "-Mcp Read, -Mcp Settings or -Mcp Play";

struct Install {
    dir: PathBuf,
}

impl Install {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("jaxe-line-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let install = Self { dir };
        install.put("jaxe/jaxe.ps1", b"");
        install.put("jaxe/version.txt", b"2026.12.24.1");
        install.put("jaxe/bin/jaxe.exe", b"");
        install.put(
            "jaxe/jaxe.ini",
            b"Shortcut=Made\r\nCrashReports=Never\r\nModMenu=Off\r\nMods=Off\r\n",
        );
        let mut program = fs::read(env!("CARGO_BIN_EXE_jaxe-launcher")).unwrap();
        let header = u32::from_le_bytes(program[0x3c..0x40].try_into().unwrap()) as usize;
        assert_eq!(program[header..header + 4], *b"PE\0\0");
        // `Subsystem` of the optional header: 2 is a program with windows, 3 one for the console.
        program[header + 24 + 68] = 2;
        install.put("launcher.exe", &program);
        install
    }

    fn put(&self, path: &str, content: &[u8]) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// What a line typed in `cmd` does, in the folder with the program.
    fn cmd(&self, line: &str) -> Output {
        Command::new("cmd")
            .raw_arg(format!("/d /s /c \"{line}\""))
            .current_dir(&self.dir)
            .env("JAXE_LAUNCHER_ROOT", self.dir.join("jaxe"))
            .env("LOCALAPPDATA", self.dir.join("local"))
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap()
    }

    /// The first lines of the console after this was typed.
    fn screen(&self, line: &str) -> String {
        self.put(
            "screen.ps1",
            b"$ui = $Host.UI.RawUI
            $top = New-Object Management.Automation.Host.Rectangle 0, 0, ($ui.BufferSize.Width - 1), 9
            [Console]::Out.Write(-join $ui.GetBufferContents($top).ForEach('Character'))",
        );
        let look = "powershell -NoProfile -ExecutionPolicy Bypass -File screen.ps1";
        let output = self.cmd(&format!("{line} & {look}"));
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn what_it_prints_goes_where_cmd_sends_it() {
    let install = Install::new("redirect");
    let piped = install.cmd(".\\launcher.exe -NoGui -PreviewLaunch | findstr JAXE_");
    let piped = String::from_utf8_lossy(&piped.stdout).into_owned();
    assert!(piped.lines().count() > 5, "{piped:?}");

    // Without `/b`, `start` gives no program the file.
    let waited =
        install.cmd("start \"\" /b /wait .\\launcher.exe -NoGui -PreviewLaunch > plan.txt");
    assert!(waited.status.success(), "{waited:?}");
    let plan = fs::read_to_string(install.dir.join("plan.txt")).unwrap();
    assert!(plan.contains("JAXE_"), "{plan:?}");
    assert_eq!(String::from_utf8_lossy(&waited.stdout), "");
}

#[test]
fn a_wrong_level_for_assistants_is_told_in_the_console_and_on_standard_error() {
    let install = Install::new("level");
    let wrong = install.cmd(".\\launcher.exe -Mcp x 2> why.txt");
    let why = fs::read_to_string(install.dir.join("why.txt")).unwrap();
    assert!(why.contains(LEVELS), "{why:?}");
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&wrong.stdout), "");

    let shown = install.screen("start \"\" /wait .\\launcher.exe -Mcp x 2> CON");
    assert!(shown.contains(LEVELS), "{shown:?}");
}

#[test]
fn what_is_sent_to_nul_does_not_show_in_the_console() {
    let install = Install::new("nul");
    // To the console first, which shows that it would be seen there.
    for (line, is_seen) in [
        ("-NoGui -PreviewLaunch > CON", true),
        ("-NoGui -PreviewLaunch > nul", false),
        ("-Mcp x 2> CON", true),
        ("-Mcp x 2> nul", false),
    ] {
        let shown = install.screen(&format!("start \"\" /b /wait .\\launcher.exe {line}"));
        assert_eq!(!shown.trim().is_empty(), is_seen, "{line}: {shown:?}");
    }
}

#[test]
fn without_webview2_it_ends_at_once_when_another_launcher_waits_for_it() {
    let install = Install::new("webview");
    let mut program = Command::new(install.dir.join("launcher.exe"))
        .current_dir(&install.dir)
        .env("JAXE_LAUNCHER_ROOT", install.dir.join("jaxe"))
        .env("LOCALAPPDATA", install.dir.join("local"))
        // A folder without a WebView2, which is looked at in place of the installed one.
        .env(
            "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
            install.dir.join("jaxe"),
        )
        .env(
            "JAXE_LAUNCHER_READY",
            r"Local\JaxeReady-0123456789abcdef0123456789abcdef",
        )
        .spawn()
        .unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(status) = program.try_wait().unwrap() {
            break status.code();
        }
        if start.elapsed() > Duration::from_secs(10) {
            // The message box of a release build is open.
            let _ = program.kill().and_then(|()| program.wait());
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(code, Some(1));
}
