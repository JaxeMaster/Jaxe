//! AMD-NR beside the engine: its own build of OptiScaler in the proxy slot of choice, its files, and the ini for the
//! picks of the Neural rendering page.

use std::fs;
use std::io;
use std::path::Path;

use crate::pairs::Pairs;
use crate::text;
use crate::ui::{Done, Kind, Stop, Ui};

use super::Kit;
use super::nrini;
use super::opti::{self, PROXIES, PROXY, Placed};
use super::optini::{self, Form};
use super::place;
use super::setup::{self, Ready};
use super::sync;

/// `Set-AmdNr`. A start without neural rendering, because its setup was skipped, has `Runtime` Off in `nr` afterwards.
pub fn set(kit: &Kit, ui: &dyn Ui, nr: &mut Pairs, env: &mut Pairs, engine: &str) -> Done<Placed> {
    if kit.has_own_opti() {
        if is_off(nr.text("Runtime")) || ui.is_console() {
            ui.say(Kind::Info, vec![text!("neural.ownIni")]);
        } else {
            // The launcher of AMD-NR installs its own OptiScaler during its setup, so this is no surprise.
            ui.toast("E946", text!("neural.ownUsed"));
        }
        let makes_frames = opti::makes_frames(&kit.opti_ini());
        return Ok(Placed::Own { makes_frames });
    }
    if !kit.has_suite() {
        return Ok(Placed::None);
    }
    let wanted = nr.text("Proxy").to_owned();
    let is_known = PROXIES.iter().any(|p| wanted.eq_ignore_ascii_case(p));
    let proxy = if is_known { &wanted } else { PROXY };
    if !opti::is_free(kit, ui, proxy)? {
        return opti::refuse(kit, ui, proxy, text!("neural.slotNr"));
    }
    if setup::initialize(kit, ui, nr.text("Runtime"), engine)? == Ready::Skip {
        nr.set("Runtime", "Off");
    }
    ui.step(text!("neural.files"), None);
    if !opti::change(kit, ui, |first| files(kit, ui, nr, proxy, first))? {
        return opti::refuse(kit, ui, proxy, text!("neural.slotNr"));
    }

    // The panel on F1 must describe the runtime that was written, also for a start that skips it.
    let shown = nrini::shown(nr);
    if !shown.is_empty() {
        env.set("JAXE_NR_SHOWN", shown);
        env.set("JAXE_NR_PROXY", kit.bin.join(proxy).display());
    }
    Ok(Placed::Ours)
}

/// All of this does nothing without the proxy, which comes last. `false` when another file took its place.
fn files(kit: &Kit, ui: &dyn Ui, nr: &Pairs, proxy: &str, first: &dyn Fn() -> Done) -> Done<bool> {
    companions(kit, ui, first)?;
    let retry = match sync::run(&kit.amdnr, &kit.bin, &|| ui.cancelled(), first) {
        Err(Stop::Failed(_)) => return Err(text!("neural.syncFailed").into()),
        retry => retry?,
    };
    ui.check()?;
    for (source, target) in retry {
        place::update(ui, &target, &source, false, first)?;
    }
    let own = kit.bin.join("OptiScaler");
    for name in ["libxess.dll", "libxess_fg.dll", "libxell.dll"] {
        let (source, target) = (kit.bin.join("xess").join(name), own.join(name));
        if source.exists() && !target.exists() {
            first()?;
            place::copy(&source, &target)?;
        }
    }
    let otter = otter(kit, ui, nr, first)?;
    let text = optini::read(&kit.amdnr.join("OptiScaler.ini"))?;
    let lines = optini::rewrite(&text, &nrini::wanted(kit, nr, otter), Form::Spaced);
    let dll = kit.amdnr.join("OptiScaler.dll");
    opti::put(kit, ui, &lines, Some(proxy), &dll, first)
}

pub fn is_off(value: &str) -> bool {
    value.is_empty() || value.eq_ignore_ascii_case("Off")
}

/// The DLLs beside the proxy. Those that did not change are only looked at, which keeps a start fast.
fn companions(kit: &Kit, ui: &dyn Ui, first: &dyn Fn() -> Done) -> Done {
    let own = kit.bin.join("OptiScaler");
    fs::create_dir_all(own.join("plugins"))?;
    for name in ["AMDNRFinalImageFlow.dll", "MochizukiNrRuntime.dll"] {
        let source = kit.amdnr.join(name);
        if source.exists() {
            place::update(ui, &kit.bin.join(name), &source, false, first)?;
        }
    }
    let Ok(entries) = fs::read_dir(kit.amdnr.join("OptiScaler")) else {
        return Ok(());
    };
    for entry in entries {
        let source = entry?.path();
        if !source.is_file() {
            continue;
        }
        let target = own.join(source.file_name().unwrap_or_default());
        if differs(&source, &target)? {
            place::update(ui, &target, &source, true, first)?;
        }
    }
    Ok(())
}

fn differs(source: &Path, target: &Path) -> io::Result<bool> {
    let new = fs::metadata(source)?;
    let Ok(old) = fs::metadata(target) else {
        return Ok(true);
    };
    let is_dll = source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dll"));
    Ok(new.len() != old.len() || is_dll && new.modified()? != old.modified()?)
}

/// OtterRR's plugin, its ini and its models; the plugin is taken out again when it is off. Says whether it is in.
fn otter(kit: &Kit, ui: &dyn Ui, nr: &Pairs, first: &dyn Fn() -> Done) -> Done<bool> {
    let plugin = kit
        .bin
        .join("OptiScaler")
        .join("plugins")
        .join("OtterRR.asi");
    if !nr.text("OtterRR").eq_ignore_ascii_case("On") || !kit.has_otter() {
        if plugin.exists() {
            first()?;
            // It is not worth failing a start for.
            let _ = place::remove(&plugin);
        }
        return Ok(false);
    }
    let from = kit.otter();
    place::update(ui, &plugin, &kit.otter_plugin(), false, first)?;
    let ini = kit.bin.join("OtterRR.ini");
    if !ini.exists() {
        first()?;
        place::copy(&from.join("OtterRR.ini"), &ini)?;
    }
    let models = kit.bin.join("OtterRR");
    if !models.exists() {
        first()?;
        // They are never looked at again, so half of them must not have the name.
        let part = place::part_of(&models);
        if part.is_dir() {
            fs::remove_dir_all(&part)?;
        }
        place::copy_tree(&from.join("OtterRR"), &part)?;
        place::rename(&part, &models)?;
    }
    Ok(true)
}
