//! `Initialize-AmdNrRuntime` and `Show-AmdNrSetup`: neural rendering needs a runtime and a model. What this PC has is
//! put together without a word; for the rest the player is asked at Play.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use crate::settings::Settings;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Picked, Question, Stop, Ui};

use super::Kit;
use super::amdnr::is_off;
use super::fetch::is_mochi;
use super::get;
use super::models::is_file;
use super::packages::Id;

/// Whether the start has neural rendering. An `Err(Stop::Cancelled)` means that the setup took over, so that the game
/// never starts while another installer writes to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    Ready,
    Skip,
}

/// What lasts until the launcher closes, by install.
#[derive(Default)]
struct Session {
    /// The setup the player chose to play without. It is only asked about again when something changed.
    skipped: Option<String>,
    picks: [String; 3],
}

static SESSIONS: Mutex<BTreeMap<PathBuf, Session>> = Mutex::new(BTreeMap::new());

fn session<T>(kit: &Kit, act: impl FnOnce(&mut Session) -> T) -> T {
    let mut all = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    act(all.entry(kit.root.clone()).or_default())
}

/// A new pick of the renderer asks again.
pub fn notice_picks(kit: &Kit, settings: &Settings) {
    let picks =
        ["AmdNrEnabled", "AmdNrQuickNr", "AmdNrRuntime"].map(|k| settings.get(k).to_owned());
    session(kit, |session| {
        if session.picks != picks {
            session.picks = picks;
            session.skipped = None;
        }
    });
}

/// What is missing for a runtime.
struct State {
    native: bool,
    mochi: bool,
    /// There is a model.
    model: bool,
    /// The player's own DLL to make one from.
    input: Option<PathBuf>,
    /// The runtime itself, or the extractor that comes with it.
    package: bool,
}

/// `Initialize-AmdNrRuntime`. `engine`: the file name of the one that starts, for the instructions.
pub fn initialize(kit: &Kit, ui: &dyn Ui, runtime: &str, engine: &str) -> Done<Ready> {
    if is_off(runtime) || kit.has_alternative(runtime) {
        return Ok(Ready::Ready);
    }
    let native = runtime.eq_ignore_ascii_case("Native Mochi");
    let mut state = State {
        native,
        mochi: native || is_mochi(runtime),
        model: false,
        input: None,
        package: false,
    };
    // This is tried at every start, also after a skip: the files may be there by now.
    if state.mochi && look(kit, ui, &mut state)? {
        return Ok(Ready::Ready);
    }
    ui.check()?;
    let setup = format!(
        "{runtime}/{}/{}/{}",
        state.model,
        state.input.is_some(),
        state.package
    );
    let same = |skipped: &String| skipped.eq_ignore_ascii_case(&setup);
    if ui.is_console() || session(kit, |s| s.skipped.as_ref().is_some_and(same)) {
        return Ok(Ready::Skip);
    }
    match ask(kit, ui, runtime, engine, &state) {
        Some(Choice::Skip) => {
            session(kit, |s| s.skipped = Some(setup));
            return Ok(Ready::Skip);
        }
        Some(Choice::Launcher) => {
            get::package(kit, ui, Id::Launcher, true)?;
            return Err(Stop::Cancelled);
        }
        Some(Choice::File) => state.input = Some(choose(kit, ui)?),
        Some(Choice::Install) => {}
        None => return Err(Stop::Cancelled),
    }
    finish(kit, ui, &state)
}

/// Finds or makes what the runtime needs from what is on this PC. Whether that is all.
fn look(kit: &Kit, ui: &dyn Ui, state: &mut State) -> Done<bool> {
    if state.native {
        state.package = !kit.is_native_runtime(&kit.native());
        state.model = kit.find_native_model();
    } else {
        state.model = kit.has_weights() || kit.import_weights();
        let runtime = "MochizukiNrRuntime.dll";
        state.package = !kit.has_mochi() && !is_file(&kit.bin.join(runtime));
    }
    if state.model {
        return Ok(!state.package);
    }
    state.input = kit.find_input();
    if !state.native {
        state.package = state.package || !kit.is_extractor();
    }
    match &state.input {
        Some(input) if !state.package => make(kit, ui, state.native, input),
        _ => Ok(false),
    }
}

fn make(kit: &Kit, ui: &dyn Ui, native: bool, input: &std::path::Path) -> Done<bool> {
    match native {
        true => kit.new_native_models(ui, input),
        false => kit.new_models(ui, input),
    }
}

/// The player's own `nvngx_dlssnr.dll`, in a version the extractors read.
fn choose(kit: &Kit, ui: &dyn Ui) -> Done<PathBuf> {
    let pick = Pick {
        what: Picked::Open,
        title: Some(text!("neural.chooseTitle")),
        filter: Some(("NVIDIA neural rendering (nvngx_dlssnr.dll)", &["dll"])),
        ..Pick::default()
    };
    let file = ui.pick(pick).ok_or(Stop::Cancelled)?;
    if !kit.is_input(&file) {
        ui.say(Kind::Warning, vec![text!("neural.wrongInput")]);
        return Err(Stop::Cancelled);
    }
    Ok(file)
}

/// Downloads the runtime and makes the model, after the player agreed.
fn finish(kit: &Kit, ui: &dyn Ui, state: &State) -> Done<Ready> {
    let make = || match &state.input {
        _ if state.model => Ok(true),
        Some(input) => make(kit, ui, state.native, input),
        None => Ok(false),
    };
    if state.native {
        let tell = |text| {
            ui.say(Kind::Warning, vec![text]);
            Ok(Ready::Skip)
        };
        if state.package && !kit.get_native(ui)? {
            return tell(text!("neural.nativeFailed"));
        }
        ui.check()?;
        if kit.is_native_runtime(&kit.native()) && make()? {
            return Ok(Ready::Ready);
        }
        return tell(text!("neural.nativeNoModel"));
    }
    if state.package && !get::package(kit, ui, Id::Mochi, false)? {
        return Err(Stop::Cancelled);
    }
    ui.check()?;
    if make()? {
        return Ok(Ready::Ready);
    }
    ui.check()?;
    ui.say(Kind::Warning, vec![text!("neural.noModelMade")]);
    Err(Stop::Cancelled)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Install,
    Launcher,
    File,
    Skip,
}

/// `Show-AmdNrSetup`. `None` when it was closed.
fn ask(kit: &Kit, ui: &dyn Ui, runtime: &str, engine: &str, state: &State) -> Option<Choice> {
    let (lines, buttons) = question(kit, runtime, engine, state);
    let (choices, buttons): (Vec<_>, Vec<_>) = buttons.into_iter().unzip();
    let answer = ui.ask(Question {
        kind: Kind::Question,
        lines,
        buttons,
    })?;
    choices.get(answer).copied()
}

fn question(
    kit: &Kit,
    runtime: &str,
    engine: &str,
    state: &State,
) -> (Vec<Text>, Vec<(Choice, Text)>) {
    let install = state.mochi && state.package && (state.model || state.input.is_some());
    let mut lines = vec![text!("neural.setup")];
    lines.push(match () {
        () if install && state.model => text!("neural.noPackage"),
        () if install => text!("neural.hasInput"),
        () if state.mochi && state.input.is_some() => text!("neural.notMade"),
        () if state.mochi => text!("neural.noModel"),
        () => text!("neural.noRuntime", runtime),
    });
    if state.native {
        lines.push(match () {
            () if install => text!("neural.nativeGet"),
            () if state.package => text!("neural.nativeChooseGet"),
            () => text!("neural.nativeChoose"),
        });
        lines.push(text!("nr.skip"));
    } else {
        if install {
            lines.push(text!("neural.mochiGet"));
        } else if state.mochi {
            lines.push(text!("neural.useLauncher", engine));
            lines.push(match state.package {
                true => text!("neural.chooseGet"),
                false => text!("neural.choose"),
            });
        } else {
            lines.push(text!("neural.useLauncherFor", engine, runtime));
        }
        lines.push(text!("neural.without"));
    }

    let mut buttons = vec![];
    if install {
        let label = match state.native {
            true => text!("neural.btn.native"),
            false => text!("neural.btn.mochi"),
        };
        buttons.push((Choice::Install, label));
    } else {
        if !state.native {
            let label = match kit.has_launcher() {
                true => text!("nr.btn.lchOn"),
                false => text!("neural.btn.launcher"),
            };
            buttons.push((Choice::Launcher, label));
        }
        if state.mochi {
            buttons.push((Choice::File, text!("neural.btn.choose")));
        }
    }
    buttons.push((Choice::Skip, text!("neural.btn.skip")));
    (lines, buttons)
}
