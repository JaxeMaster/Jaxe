//! The mouse and keyboard controls in and out of a file. The engine does it: it knows its own files, checks an import
//! and backs up the active controls before it replaces them.

use crate::ctx::Ctx;
use crate::launch::{self, Run};
use crate::process;
use crate::text;
use crate::ui::{Done, Kind, Pick, Picked, Stop, Ui};

/// Names another file for the controls, in Advanced switches.
const OWN_FILE: &str = "JAXE_MNK_BINDINGS";

/// `Invoke-BindingTransfer`.
pub fn transfer(ctx: &Ctx, ui: &dyn Ui, import: bool) -> Done {
    super::check_idle()?;
    let what = if import { Picked::Open } else { Picked::Save };
    let file = ui
        .pick(Pick {
            what,
            filter: Some(("Bindings", &["ini"])),
            ..Pick::default()
        })
        .ok_or(Stop::Cancelled)?;
    if !import && file.exists() {
        return Err(text!("bindings.exists").into());
    }
    // The game may have been started meanwhile.
    super::check_idle()?;
    let settings = ctx.settings();
    let hardware = ctx.machine.for_rules(&settings);
    let plan = launch::plan(ctx, &hardware, &settings, Run::Preview, None);
    let mut engine = process::hidden(&ctx.install.engine());
    engine.current_dir(&ctx.install.root).arg("bindings");
    if import {
        engine.arg("--import");
    }
    engine.arg(&file).env_remove(OWN_FILE);
    if let Some(own) = plan.env.get(OWN_FILE).filter(|own| !own.is_empty()) {
        engine.env(OWN_FILE, own);
    }
    let output = engine.output()?;
    if !output.status.success() {
        return Err(super::plain(&output.stderr).into());
    }
    ui.say(
        Kind::Info,
        vec![text!("bindings.done"), super::plain(&output.stdout)],
    );
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Script;

    /// An install whose engine writes down how it was started.
    fn install(name: &str, ends: &str) -> (Test, Script, PathBuf) {
        let t = testing::ctx(name);
        testing::program(
            &t.ctx.install.engine(),
            &format!(
                "printf '%s\\n' \"$PWD\" \"[$JAXE_MNK_BINDINGS]\" \"$@\" > \"$0.args\"\n{ends}"
            ),
        );
        let file = t.dir().join("my own controls.ini");
        let ui = Script::default();
        ui.files.lock().unwrap().push(file.clone());
        (t, ui, file)
    }

    fn arguments(t: &Test) -> Vec<String> {
        let text = fs::read_to_string(t.ctx.install.bin().join("jaxe.exe.args")).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn the_engine_gets_the_file_as_one_argument_and_its_words_are_shown() {
        let (t, ui, file) = install("bindings-in", "echo 'Previous bindings saved to old.ini'");
        transfer(&t, &ui, true).unwrap();
        assert_eq!(
            arguments(&t)[1..],
            ["[]", "bindings", "--import", file.to_str().unwrap()]
        );
        assert_eq!(
            ui.told(),
            ["Bindings saved.\nPrevious bindings saved to old.ini"]
        );
    }

    #[test]
    fn an_engine_that_refuses_the_file_says_why() {
        let (t, ui, _) = install("bindings-bad", "echo 'line 3 is not a binding' >&2; exit 1");
        let end = transfer(&t, &ui, true);
        assert_eq!(
            end,
            Err(super::super::plain(b"line 3 is not a binding").into())
        );
    }

    #[test]
    fn an_export_does_not_touch_a_file_that_is_there() {
        let (t, ui, file) = install("bindings-out", "");
        fs::write(&file, "mine").unwrap();
        assert_eq!(
            transfer(&t, &ui, false),
            Err(text!("bindings.exists").into())
        );
        assert!(!t.ctx.install.bin().join("jaxe.exe.args").exists());
    }
}
