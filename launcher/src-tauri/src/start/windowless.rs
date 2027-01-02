//! `-NoGui` and what goes with it: the work of `jaxe.ps1` between its window's code and its functions.

use std::io::{Write, stderr, stdout};
use std::path::PathBuf;
use std::sync::Arc;

use crate::cli::{Line, PortableSave};
use crate::ctx::{Ctx, NoWindow};
use crate::install::Install;
use crate::launch::{self, Run};
use crate::schema::schema;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Question, Stop, Ui};
use crate::{addons, saves, tune, updates};

use super::{How, start};

/// Does what the command line asks for and returns the exit code of `jaxe.ps1`.
pub fn run(line: &Line) -> u8 {
    let ui = Direct::new();
    end(&ui, work(&ui, line))
}

/// Before the window: what can only be wrong with the command line itself, and the save profile it names.
pub fn check(line: Result<Line, Text>) -> Result<Line, u8> {
    let checked = line.map_err(Stop::from).and_then(|line| {
        check_line(&line)?;
        if !line.is_windowless() && !line.save_identity.is_empty() {
            let ctx = context(&line)?;
            saves::set_identity(&ctx, &line.save_identity, true)?;
        }
        Ok(line)
    });
    checked.map_err(|stop| end(&Direct::new(), Err(stop)))
}

fn end(ui: &dyn Ui, result: Done) -> u8 {
    match result {
        Ok(()) | Err(Stop::Cancelled) => 0,
        Err(Stop::Failed(lines)) => {
            let why: Vec<_> = lines.iter().map(Text::english).collect();
            ui.say(
                Kind::Error,
                vec![text!("start.launcherError", &why.join("\n\n"))],
            );
            1
        }
    }
}

fn check_line(line: &Line) -> Done {
    let (options, other) = (&line.options, line.benchmark || line.tune != 0);
    if options.irradiance_limit && (!options.no_gui || other) {
        return Err(text!("start.irradiance").into());
    }
    if options.rx6700_test && (other || options.irradiance_limit) {
        return Err(text!("hardware.rx6700").into());
    }
    Ok(())
}

fn context(line: &Line) -> Done<Arc<Ctx>> {
    let install = Install::find().ok_or_else(|| Stop::from(text!("app.none")))?;
    Ok(Ctx::new(install, line.options.clone(), Box::new(NoWindow)))
}

fn work(ui: &dyn Ui, line: &Line) -> Done {
    let ctx = &context(line)?;
    // Before anything else reads the install.
    updates::recover(&ctx.install.root)?;
    act(ctx, ui, line)
}

pub(super) fn act(ctx: &Arc<Ctx>, ui: &dyn Ui, line: &Line) -> Done {
    if let Some(problem) = ctx.machine.test_problem() {
        return Err(problem.into());
    }
    match line.save_identity.as_str() {
        "" => saves::set_identity(ctx, &saves::active_identity(ctx), false)?,
        id => saves::set_identity(ctx, id, true)?,
    }
    if !ctx.game.running() {
        addons::remove_old_mods(ctx);
    }
    if line.tune != 0 {
        let target = line.tune.to_string();
        if !schema().choices("FrameRate").contains(&target) {
            return Err(text!("start.tuneTarget", &target).into());
        }
        print(&tune::tune(ctx, ui, line.tune.unsigned_abs(), true)?);
        return Ok(());
    }
    let mut settings = ctx.settings();
    if line.options.irradiance_limit {
        settings.set("Engine", "Newest");
    }
    if super::compat::needs_classic(super::compat::Action::Launch, |k| settings.get(k)) {
        return Err(text!("start.requiresClassic").into());
    }
    if line.preview_launch {
        let lines = launch::dry_run_lines(ctx, &settings);
        lines.iter().for_each(|line| print(line));
        return Ok(());
    }
    if let Some(action) = line.portable_save.filter(|_| !line.benchmark)
        && let Err(Stop::Failed(lines)) = saves::portable(ctx, ui, action == PortableSave::Restore)
    {
        // The game starts all the same: F10 asked for a restart.
        ui.say(Kind::Error, lines);
    }
    if line.benchmark {
        return tune::benchmark(ctx, ui);
    }
    start(ctx, ui, &settings, &How::new(Run::Play)).map(drop)
}

/// `println!` ends the program when nobody reads what it prints.
fn print(line: &str) {
    let _ = writeln!(stdout(), "{line}");
}

/// Talks to the player without the launcher's window: in the console that started it, or with a message box when that
/// cannot be seen (a shortcut, or the hidden PowerShell of a restart from F10). A question always is a box, as in
/// `jaxe.ps1`: a script that starts the game must not hang on it unseen.
pub struct Direct {
    console: bool,
}

impl Direct {
    pub fn new() -> Self {
        Self {
            console: system::attach_console(),
        }
    }
}

impl Ui for Direct {
    fn step(&self, _: Text, _: Option<f64>) {}

    fn ask(&self, question: Question) -> Option<usize> {
        if self.console && question.buttons.len() == 1 {
            for line in &question.lines {
                let _ = writeln!(stderr(), "{}", line.english());
            }
            return Some(0);
        }
        system::ask(&question)
    }

    fn toast(&self, _: &'static str, text: Text) {
        let _ = writeln!(stderr(), "{}", text.english());
    }

    fn pick(&self, pick: Pick) -> Option<PathBuf> {
        system::pick(pick)
    }

    fn cancelled(&self) -> bool {
        false
    }

    fn is_console(&self) -> bool {
        true
    }
}

/// For a line that nobody has to see: shows it in the console that started the launcher, if one did.
pub fn attach_console() {
    system::attach_console();
}

#[cfg(windows)]
mod system {
    use std::path::PathBuf;

    use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
    };
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetConsoleMode, GetConsoleWindow, GetStdHandle,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, IsWindowVisible};

    use crate::text::Text;
    use crate::ui::{Kind, Pick, Picked, Question};

    /// Whether the player sees what is printed, unless they sent it somewhere else.
    pub fn attach_console() -> bool {
        // SAFETY: the window is only asked about itself, and its name goes into a buffer of the length given. The
        // handles are the ones this process was started with, and nothing closes them.
        unsafe {
            let given = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|which| {
                let (handle, mut flags) = (GetStdHandle(which), 0);
                // Without a redirection it can be the number of a handle that only the parent has.
                let is_ours = GetHandleInformation(handle, &mut flags) != 0
                    && flags & HANDLE_FLAG_INHERIT != 0;
                (which, handle, is_ours)
            });
            // A debug build has a console already, and then this fails.
            AttachConsole(ATTACH_PARENT_PROCESS);
            // It takes the place of a file, a pipe or NUL that `cmd` has sent the output to.
            for (which, handle, _) in given.into_iter().filter(|(.., is_ours)| *is_ours) {
                let is_elsewhere = match GetFileType(handle) {
                    FILE_TYPE_DISK | FILE_TYPE_PIPE => true,
                    // NUL is one like the console, but has no console mode.
                    FILE_TYPE_CHAR => GetConsoleMode(handle, &mut 0) == 0,
                    _ => false,
                };
                if is_elsewhere {
                    SetStdHandle(which, handle);
                }
            }
            let window = GetConsoleWindow();
            if window.is_null() {
                return false;
            }
            let mut name = [0_u16; 64];
            let length = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
            let name = String::from_utf16_lossy(&name[..length.max(0) as usize]);
            // Windows Terminal shows the text itself and keeps an invisible window.
            name == "PseudoConsoleWindow" || IsWindowVisible(window) != 0
        }
    }

    pub fn ask(question: &Question) -> Option<usize> {
        let lines: Vec<_> = question.lines.iter().map(Text::english).collect();
        let names: Vec<_> = question.buttons.iter().map(Text::english).collect();
        let buttons = match &names[..] {
            [one] => MessageButtons::OkCustom(one.clone()),
            [one, two] => MessageButtons::OkCancelCustom(one.clone(), two.clone()),
            [one, two, three] => {
                MessageButtons::YesNoCancelCustom(one.clone(), two.clone(), three.clone())
            }
            _ => return None,
        };
        let level = match question.kind {
            Kind::Info | Kind::Question | Kind::Listing => MessageLevel::Info,
            Kind::Warning => MessageLevel::Warning,
            Kind::Error => MessageLevel::Error,
        };
        let answer = MessageDialog::new()
            .set_title("jaxe")
            .set_description(lines.join("\n\n"))
            .set_level(level)
            .set_buttons(buttons)
            .show();
        match answer {
            MessageDialogResult::Ok | MessageDialogResult::Yes => Some(0),
            MessageDialogResult::Custom(name) => names.iter().position(|n| *n == name),
            MessageDialogResult::No | MessageDialogResult::Cancel => None,
        }
    }

    pub fn pick(pick: Pick) -> Option<PathBuf> {
        let mut dialog = FileDialog::new();
        if let Some(title) = pick.title {
            dialog = dialog.set_title(title.english());
        }
        if let Some((name, extensions)) = pick.filter {
            dialog = dialog.add_filter(name, extensions);
        }
        if let Some(start) = pick.start.filter(|dir| dir.is_dir()) {
            dialog = dialog.set_directory(start);
        }
        if let Some(name) = pick.name {
            dialog = dialog.set_file_name(name);
        }
        match pick.what {
            Picked::Open => dialog.pick_file(),
            Picked::Save => dialog.save_file(),
            Picked::Folder => dialog.pick_folder(),
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::path::PathBuf;

    use crate::ui::{Console, Pick, Question, Ui};

    pub fn attach_console() -> bool {
        true
    }

    pub fn ask(question: &Question) -> Option<usize> {
        Console.ask(question.clone())
    }

    pub fn pick(_: Pick) -> Option<PathBuf> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use crate::ui::Script;

    fn line(words: &str) -> Line {
        Line::parse(words.split_whitespace().map(str::to_owned)).unwrap()
    }

    #[test]
    fn test_options_only_go_with_a_start_they_can_test() {
        for good in [
            "",
            "-NoGui",
            "-NoGui -IrradianceLimit",
            "-Rx6700Test",
            "-Rx6700Test -NoGui",
            "-Benchmark -MeshGuardTest",
        ] {
            assert_eq!(check_line(&line(good)), Ok(()), "{good}");
        }
        for bad in [
            "-IrradianceLimit",
            "-NoGui -IrradianceLimit -Benchmark",
            "-NoGui -IrradianceLimit -Tune 60",
            "-Rx6700Test -Benchmark",
            "-Rx6700Test -Tune 60",
            "-NoGui -Rx6700Test -IrradianceLimit",
        ] {
            assert!(check_line(&line(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_error_ends_with_code_1_and_a_cancelled_start_with_0() {
        let ui = Script::default();
        assert_eq!(end(&ui, Ok(())), 0);
        assert_eq!(end(&ui, Err(Stop::Cancelled)), 0);
        assert_eq!(ui.told(), [""; 0]);
        assert_eq!(end(&ui, Err(text!("start.playFirst").into())), 1);
        assert!(ui.told()[0].contains(&text!("start.playFirst").english()));
    }

    #[cfg(windows)]
    #[test]
    fn download_markers_survive_windowless_startup() {
        use testing::marker;
        let test = testing::ctx("marked-cli");
        let files = [
            "bin/jaxe.exe",
            "bin/mods/user.txt",
            "optiscaler/local.ini",
            "amdnr/user.txt",
            "mods/outside.txt",
        ]
        .map(|name| test.file(&format!("jaxe/{name}"), "inert"));
        for path in &files {
            marker::mark(path);
        }
        let line = line("-NoGui -Rx6700Test");
        let ctx = Ctx::new(
            Install::new(test.install.root.clone(), test.dir().join("local")),
            line.options.clone(),
            Box::new(NoWindow),
        );
        ctx.machine.set(crate::hardware::Hardware::default());
        assert_eq!(
            act(&ctx, &Script::default(), &line),
            Err(text!("hardware.rx6700").into())
        );
        for path in files {
            marker::check(&path);
        }
    }

    #[test]
    fn what_cannot_be_done_says_so_before_anything_starts() {
        let test = testing::ctx("start-windowless");
        let install = || Install::new(test.install.root.clone(), test.dir().join("local"));
        for (words, why) in [
            ("-Tune 61", text!("start.tuneTarget", "61")),
            ("-Tune -5", text!("start.tuneTarget", "-5")),
            ("-NoGui -Rx6700Test", text!("hardware.rx6700")),
        ] {
            let (ui, line) = (Script::default(), line(words));
            let ctx = Ctx::new(install(), line.options.clone(), Box::new(NoWindow));
            ctx.machine.set(crate::hardware::Hardware::default());
            assert_eq!(act(&ctx, &ui, &line), Err(why.into()), "{words}");
            assert_eq!(ui.told(), [""; 0]);
        }
        assert!(!test.install.logs().exists());
    }
}
