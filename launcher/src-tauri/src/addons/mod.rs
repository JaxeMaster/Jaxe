//! Add-ons that load into the game: VISE, FasterMP, Kerosene, the Agility SDK, the mod catalogue, the radio, the mods
//! folder.

mod add;
mod added;
mod agility;
mod base;
mod catalog;
mod channel;
mod delete;
mod kerosene;
mod manage;
mod mod_files;
mod old;
mod order;
mod pins;
mod place;
mod radio;
mod sixm;
mod turn;
mod vise;
mod vise_files;
mod vise_menu;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::launch::Menus;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::text::Text;
use crate::transfer::saved;
use crate::ui::{Done, Kind, Ui};
use crate::{job, open, text};
use base::Base;
use catalog::{Out, Start};
use pins::pins;
use place::remove_left;

/// What a start needs to know about the add-ons it set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub menus: Menus,
    /// The mod menu was wanted and possible, whether or not it could be set up: `$viseOn`.
    pub vise_wanted: bool,
    pub deployed_mods: Vec<String>,
}

/// The part of `Start-Game` from `Remove-OldMods` to `Get-Agility`. Says itself what could not be set up.
/// `Err(Stop::Cancelled)` when nothing should start. `bench` (`Run::is_bench`): it has no community mods.
pub fn prepare_run(
    ctx: &Arc<Ctx>,
    ui: &dyn Ui,
    settings: &Settings,
    bench: bool,
) -> Done<Prepared> {
    remove_old_mods(ctx);
    let base = Base::of(ctx);
    if !(base.game_open)() {
        sixm::remove_old(&base);
    }
    set_up(&base, ui, settings, bench)
}

pub(crate) fn menu_removal_failed(ctx: &Arc<Ctx>) -> bool {
    let base = Base::of(ctx);
    base.session().vise_remove_failed
}

fn set_up(base: &Base, ui: &dyn Ui, s: &Settings, bench: bool) -> Done<Prepared> {
    ui.step(text!("addons.preparing"), None);
    // Kerosene also needs the rebuilt core of VISE beside multiplayer.
    let together = !s.on("Multiplayer") || vise_files::works_with_multiplayer(base);
    let vise_wanted = s.on("ModMenu") && together;
    let vise = set_up_vise(base, ui, s, vise_wanted)?;
    set_up_multiplayer(base, ui, s)?;
    let wanted = s.on("Kerosene") && !s.is("Mods", "Off") && together;
    let kerosene =
        kerosene::set_channel(base, ui, wanted, s.is("KeroseneChannel", "Latest upstream"))?;
    if wanted && !kerosene {
        ui.say(Kind::Info, vec![text!("addons.keroseneFailed")]);
    }
    let start = Start {
        settings: s,
        bench,
        vise_in: vise,
    };
    let deployed_mods = catalog::set_all(base, ui, start)?;
    if !agility::get(base, ui, false)? {
        let version = &pins().agility.version;
        ui.say(Kind::Warning, vec![text!("addons.sdkWrong", version)]);
    }
    ui.check()?;
    Ok(Prepared {
        menus: Menus { vise, kerosene },
        vise_wanted,
        deployed_mods,
    })
}

fn set_up_vise(base: &Base, ui: &dyn Ui, s: &Settings, wanted: bool) -> Done<bool> {
    base.session().vise_why = Some(text!("addons.why.viseOffline"));
    let multiplayer = s.on("Multiplayer");
    let deployed = vise_files::set_for_play(base, ui, wanted, multiplayer)?;
    if multiplayer && !deployed && base.session().vise_remove_failed {
        return Err(text!("msg.viseBusy").into());
    }
    if wanted && !deployed {
        let (why, conflict) = {
            let mut session = base.session();
            (session.vise_why.take(), session.vise_conflict)
        };
        let why = why.unwrap_or_else(|| text!("addons.why.viseOffline"));
        match conflict {
            Some(_) => ui.say(Kind::Warning, vec![why]),
            None => ui.say(
                Kind::Info,
                vec![text!("addons.viseFailed", why), text!("addons.withoutIt")],
            ),
        }
    } else if !wanted && s.on("ModMenu") {
        ui.say(Kind::Warning, vec![text!("msg.viseMultiplayer")]);
    }
    Ok(deployed)
}

fn set_up_multiplayer(base: &Base, ui: &dyn Ui, s: &Settings) -> Done {
    let on = s.on("Multiplayer");
    if on && s.is("Mods", "Off") {
        ui.say(Kind::Info, vec![text!("addons.sixmNeedsMods")]);
    } else if !sixm::set(base, ui, on)? && on {
        ui.say(Kind::Info, vec![text!("addons.sixmMissing")]);
    }
    Ok(())
}

/// `Set-StoryQuicksave`, once the engine's switches are known. `bench` as for `prepare_run`.
pub fn set_story_quicksave(
    ctx: &Ctx,
    env: &mut Pairs,
    settings: &Settings,
    bench: bool,
    vise_deployed: bool,
) {
    vise_menu::set_story_quicksave(&Base::of(ctx), env, settings, bench, vise_deployed);
}

/// `Get-ViseInfo`: the mod menu's lines for the log.
pub fn vise_info(ctx: &Ctx, deployed: bool) -> Vec<String> {
    vec![vise_files::info(&Base::of(ctx), deployed)]
}

/// `Remove-OldMods`: takes away files of older versions.
pub fn remove_old_mods(ctx: &Ctx) {
    old::remove_old_mods(&ctx.install.root);
}

pub fn begin(ctx: &Arc<Ctx>) {
    let base = Base::of(ctx);
    if !(base.game_open)() {
        remove_old_mods(ctx);
        sixm::remove_old(&base);
    }
    clean_up(&base, SystemTime::now());
}

/// Removes what a launcher that was stopped half way left beside the add-ons: downloads and copies in work, which can
/// have gigabytes.
fn clean_up(base: &Base, now: SystemTime) {
    let (root, addons) = (&base.root, base.root.join("addons"));
    for (folder, name) in [
        (root, "vise"),
        (root, "kerosene"),
        (&root.join("sixm"), "mods"),
        // The copy of a file that was looked at before it was added as a mod.
        (&root.join("addons"), "mod-add"),
    ] {
        remove_left(folder, name, now);
    }
    for m in &pins().mods {
        remove_left(&addons, &m.key, now);
        remove_left(&addons.join(&m.key), "files", now);
    }
}

/// What the Mods page shows beside its settings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Known {
    /// The key that opens VISE's menu.
    menu_key: String,
    mods: Vec<KnownMod>,
    /// The file the player may add as a mod, once it was looked at.
    adding: Option<add::Plan>,
    /// The mods in the folders.
    installed: manage::List,
    /// The mods of the list to find some that are there already, by their names in it.
    found: Vec<&'static str>,
}

#[derive(Serialize)]
struct KnownMod {
    key: &'static str,
    /// Empty when it is not installed.
    version: String,
    /// There is something of it to delete, also when that is not all of it.
    there: bool,
    /// Why it stays out of the game although it is on.
    out: Option<Text>,
}

pub fn refresh(ctx: &Arc<Ctx>) {
    // One after the other: a look that began before a switch must not show the old state after it.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let base = Base::of(ctx);
    let settings = ctx.settings();
    let mods = pins().mods.iter().map(|m| known_mod(&base, m, &settings));
    let adding = base.session().adding.as_ref().map(|s| s.plan.clone());
    ctx.fact(
        "addons",
        &Known {
            menu_key: vise_menu::shown(&base),
            mods: mods.collect(),
            adding,
            installed: manage::list(&base),
            found: manage::there(&base),
        },
    );
}

fn known_mod(base: &Base, m: &'static pins::Mod, settings: &Settings) -> KnownMod {
    let out = catalog::stays_out(base, m, start_now(settings));
    let version = catalog::version(base, m);
    KnownMod {
        key: &m.key,
        there: !version.is_empty() || catalog::is_there(base, m),
        version,
        out: out.filter(|out| *out != Out::Off).map(Out::text),
    }
}

/// What a start with these settings would do.
fn start_now(settings: &Settings) -> Start<'_> {
    Start {
        settings,
        bench: false,
        vise_in: settings.on("ModMenu"),
    }
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

fn named(value: Value) -> Result<&'static pins::Mod, Refusal> {
    catalog::find(&input::<Key>(value)?.key).ok_or(Refusal::Unknown)
}

/// The place of a file in the list of Delete Mod, or its number in the list of the page.
#[derive(Deserialize)]
struct Id {
    id: usize,
}

/// The number of a look at a file that may become a mod, and the player's tick.
#[derive(Deserialize)]
struct Look {
    id: u64,
    #[serde(default)]
    sure: bool,
}

/// The launcher closes.
pub fn end(ctx: &Arc<Ctx>) {
    add::end(ctx);
}

/// What dropping files on the window would do.
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Drag {
    /// One file with the ending of a mod is looked at.
    Mod,
    Several,
    Other,
    /// A job runs, or the page shows a look at another file: one question after the other.
    Busy,
}

impl Drag {
    fn of(ctx: &Arc<Ctx>, paths: &[PathBuf]) -> Option<Self> {
        Some(match paths {
            [] => return None,
            [path] if !add::is_offered(path) => Self::Other,
            [_] if ctx.jobs.busy() || Base::of(ctx).session().adding.is_some() => Self::Busy,
            [_] => Self::Mod,
            _ => Self::Several,
        })
    }

    /// The page shows it over the window and never hears a name or a path. After a drop it only says why nothing
    /// happens.
    fn show(ctx: &Ctx, drag: Option<Self>, dropped: bool) {
        let shown = drag.map(|what| json!({ "what": what, "dropped": dropped }));
        ctx.fact("drag", &shown);
    }
}

/// Files are held over the window, or have left it again when there are none.
pub fn dragged(ctx: &Arc<Ctx>, paths: &[PathBuf]) {
    Drag::show(ctx, Drag::of(ctx, paths), false);
}

/// Files were dropped on the window. A mod is looked at as if it had been picked; nothing is added by it.
pub fn dropped(ctx: &Arc<Ctx>, paths: &[PathBuf]) {
    let mut drag = Drag::of(ctx, paths);
    if let (Some(Drag::Mod), [path]) = (drag, paths) {
        let path = path.clone();
        let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| add::pick(ctx, ui, Some(path));
        // A job may have started since.
        drag = job::start(ctx, "addons.pickMod", work)
            .err()
            .map(|_| Drag::Busy);
    }
    Drag::show(ctx, drag, true);
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    let base = Base::of(ctx);
    match name {
        "update" => {
            let m = named(value)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| {
                catalog::update(&Base::of(ctx), ui, m, &ctx.settings())
            };
            Ok(job::start(ctx, "addons.update", work)?.into())
        }
        "delete" => {
            let m = named(value)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| {
                delete::delete_mod(&Base::of(ctx), ui, m, || turn_off(ctx, m)).map(|()| None)
            };
            Ok(job::start(ctx, "addons.delete", work)?.into())
        }
        // What a mod that was just turned on needs: `refresh` may not have seen the switch yet.
        "mod" => {
            let m = named(value)?;
            reply(known_mod(&base, m, &ctx.settings()))
        }
        "order" => reply(order::list(&base)?),
        "saveOrder" => {
            order::save(&base, &input::<Vec<order::Pick>>(value)?)?;
            ctx.touch();
            Ok(Value::Null)
        }
        // The player may have changed something in the folders.
        "look" => {
            refresh(ctx);
            Ok(Value::Null)
        }
        "switchMod" => {
            let done = manage::switch(&base, input(value)?);
            // Also after a refusal: the list may be out of date.
            refresh(ctx);
            done.map(|()| Value::Null)
        }
        "deleteMod" => {
            let file = manage::own_file(&base, input::<Id>(value)?.id);
            let file = file.inspect_err(|_| refresh(ctx))?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| {
                delete::delete_file(&Base::of(ctx), ui, &file).map(|()| None)
            };
            Ok(job::start(ctx, "addons.deleteMod", work)?.into())
        }
        "openFound" => {
            manage::open_page(&input::<Key>(value)?.key)?;
            Ok(Value::Null)
        }
        "files" => reply(delete::list(&base)?),
        "deleteFile" => {
            let file = delete::listed(&base, input::<Id>(value)?.id).ok_or(Refusal::Unknown)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| {
                delete::delete_file(&Base::of(ctx), ui, &file).map(|()| None)
            };
            Ok(job::start(ctx, "addons.deleteFile", work)?.into())
        }
        "pickMod" => {
            let work = |ctx: &Arc<Ctx>, ui: &dyn Ui| add::pick(ctx, ui, None);
            Ok(job::start(ctx, "addons.pickMod", work)?.into())
        }
        // Only the copy that was shown, and only with the tick.
        "addMod" => {
            let Look { id, sure } = input(value)?;
            let staged = base.session().adding.clone();
            let staged = staged.filter(|s| sure && s.plan.id == id);
            let staged = staged.ok_or(Refusal::Unknown)?;
            let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| add::confirmed(ctx, ui, &staged);
            Ok(job::start(ctx, "addons.addMod", work)?.into())
        }
        "forgetMod" => {
            add::forget(ctx, input::<Look>(value)?.id);
            Ok(Value::Null)
        }
        "openMods" => open_folder(&base.mods()),
        "openScripts" => open_folder(&base.bin().join("scripts")),
        "updateVise" => start(ctx, "addons.updateVise", update_vise),
        "updateMultiplayer" => start(ctx, "addons.updateMultiplayer", |base, ui, s| {
            sixm::update(base, ui, s.on("Multiplayer"))
        }),
        "updateKerosene" => start(ctx, "addons.updateKerosene", |base, ui, s| {
            let active = s.on("Kerosene")
                && !s.is("Mods", "Off")
                && (!s.on("Multiplayer") || vise_files::works_with_multiplayer(base));
            kerosene::update(base, ui, active, s.is("KeroseneChannel", "Latest upstream"))
        }),
        "updateDirectx" => start(ctx, "addons.updateDirectx", |base, ui, _| {
            agility::update(base, ui)
        }),
        "radio" => start(ctx, "addons.radio", |base, ui, _| get_radio(base, ui)),
        "openAmd" => reply(open_amd_software()?),
        _ => Err(Refusal::Unknown),
    }
}

/// `Set-FixSetting $key 'Off'`
fn turn_off(ctx: &Ctx, m: &pins::Mod) -> Done {
    saved(ctx.change(&[(&m.key, "Off")]))
}

type Work = fn(&Base, &dyn Ui, &Settings) -> Done<Option<Text>>;

fn start(ctx: &Arc<Ctx>, name: &'static str, work: Work) -> Reply {
    let work = move |ctx: &Arc<Ctx>, ui: &dyn Ui| work(&Base::of(ctx), ui, &ctx.settings());
    Ok(job::start(ctx, name, work)?.into())
}

/// `Update-ViseNow`: Tools, Update VISE. Looks now, not after the hours between two looks.
fn update_vise(base: &Base, ui: &dyn Ui, settings: &Settings) -> Done<Option<Text>> {
    if (base.game_open)() {
        ui.say(Kind::Warning, vec![text!("addons.closeForVise")]);
        return Ok(None);
    }
    let _ = fs::remove_file(vise::dir(base).join("checked.txt"));
    base.session().vise_checked = false;
    let ready = vise::get(base, ui)?;
    if !ready || settings.on("ModMenu") && !vise_files::set(base, ui, true)? {
        let (why, conflict) = {
            let mut session = base.session();
            (session.vise_why.take(), session.vise_conflict)
        };
        let why = why.unwrap_or_else(|| text!("addons.why.viseOffline"));
        let said = match conflict.filter(|_| ready) {
            Some(_) => why,
            None => text!("addons.viseNotUpdated", why),
        };
        ui.say(Kind::Warning, vec![said]);
        return Ok(None);
    }
    let note = base.session().vise_note.clone();
    Ok(Some(text!("addons.said", &note)))
}

fn get_radio(base: &Base, ui: &dyn Ui) -> Done<Option<Text>> {
    let Some(station) = radio::install(base, ui)? else {
        ui.say(Kind::Warning, vec![text!("addons.radioFailed")]);
        return Ok(None);
    };
    let lines = vec![text!("addons.radioDone"), text!("addons.radioMusic")];
    ui.say(Kind::Info, lines);
    let _ = open::folder(&station.join("music"));
    Ok(None)
}

fn open_folder(path: &Path) -> Reply {
    fs::create_dir_all(path)?;
    open::folder(path).map_err(|_| Refusal::Failed {
        lines: vec![text!("app.openFailed")],
    })?;
    Ok(Value::Null)
}

/// AMD Software, the only place that turns on the driver's own frame generation. Whether it is installed.
fn open_amd_software() -> Result<bool, Refusal> {
    let programs = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let programs = programs.unwrap_or_else(|| r"C:\Program Files".into());
    let program = programs.join(pins::local(r"AMD\CNext\CNext\RadeonSoftware.exe"));
    if !program.is_file() {
        return Ok(false);
    }
    Command::new(program).spawn()?;
    Ok(true)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn prepare_offline(root: &Path, ui: &dyn Ui, s: &Settings) -> Done<Prepared> {
    let base = Base::testing(root, Arc::new(tests::Pages::default()));
    set_up(&base, ui, s, false)
}
