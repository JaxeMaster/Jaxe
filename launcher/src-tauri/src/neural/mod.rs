//! Neural rendering and the frame generation of others: OptiScaler, XeSS, ANR and AMD-NR.

mod amdnr;
mod bits;
mod fetch;
mod get;
mod install;
mod models;
mod nrini;
mod opti;
mod optini;
mod packages;
mod pins;
mod place;
mod prepare;
pub(crate) mod provider;
mod quick;
mod runtime;
mod setup;
mod sync;
mod users;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::hardware::Hardware;
use crate::job;
use crate::launch::{Plan, Run};
use crate::settings::Settings;
use crate::text::Text;
use crate::ui::{Done, Kind, Stop, Ui};
use crate::{open, process, start, text};

use bits::Bits;
use packages::Id;
use pins::{PINS, Pins};
pub use quick::{GONE, gone};

/// Where everything is, and what may be put there.
struct Kit {
    root: PathBuf,
    bin: PathBuf,
    /// `amdnr\`: the packages of AMD-NR as they were unpacked.
    amdnr: PathBuf,
    /// `%LOCALAPPDATA%`.
    local: PathBuf,
    pins: Pins,
    /// Whether one of these programs runs, or the launcher's own GPU check, which loads the same files.
    is_running: fn(&[&str]) -> bool,
}

impl Kit {
    fn of(ctx: &Ctx) -> Self {
        let root = ctx.install.root.clone();
        Self {
            bin: ctx.install.bin(),
            amdnr: root.join("amdnr"),
            local: ctx.install.local().to_owned(),
            root,
            pins: PINS,
            is_running: |names| !process::none_runs(names),
        }
    }
}

/// A path below `dir`, written as Windows writes it.
fn under(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.to_owned();
    path.extend(name.split('\\'));
    path
}

/// The part of `Start-Game` from `$needXess` on: updates and downloads the packages this plan needs,
/// asks about them, sets their files up beside the engine, and changes the plan where one is missing. Also cleans up
/// what an earlier plan left there. `Err(Stop::Cancelled)` when nothing should start.
pub fn prepare(
    ctx: &Arc<Ctx>,
    ui: &dyn Ui,
    hardware: &Hardware,
    settings: &Settings,
    plan: &mut Plan,
    run: Run,
) -> Done {
    let engine = start::select_engine(&ctx.install, hardware, settings, run);
    let engine = engine.file_name().unwrap_or_default().to_string_lossy();
    let start = prepare::Start {
        kit: &Kit::of(ctx),
        ui,
        transfers: &Bits,
        hardware,
        settings,
        engine: &engine,
        run,
    };
    start.prepare(plan)
}

/// `Resolve-AmdNrQuick`: the settings with the picks of the quick neural setup filled in.
pub fn resolve_quick(settings: &Settings) -> Settings {
    quick::resolve(settings)
}

pub fn begin(_: &Arc<Ctx>) {}

/// What the window shows of a package.
#[derive(Serialize)]
struct Shown {
    installed: bool,
    /// As its receipt has it, which may be older than what the launcher would download. Empty for one without.
    version: String,
    /// What a download gets.
    newest: &'static str,
}

/// The fact `neural`: the packages by their ids.
fn tell(ctx: &Ctx) {
    let kit = Kit::of(ctx);
    let packages: serde_json::Map<_, _> = Id::ALL
        .into_iter()
        .map(|id| {
            let package = kit.package(id);
            let shown = Shown {
                installed: kit.has(id),
                version: package.read_stamp().map(|s| s.version).unwrap_or_default(),
                newest: package.file.version,
            };
            (id.name().to_owned(), serde_json::json!(shown))
        })
        .collect();
    ctx.fact("neural", &packages);
}

pub fn refresh(ctx: &Arc<Ctx>) {
    setup::notice_picks(&Kit::of(ctx), &ctx.settings());
    tell(ctx);
}

#[derive(Deserialize)]
struct Which {
    id: Id,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    let id = match name {
        // The files may have changed since: another launcher, or the player in Explorer.
        "look" => {
            tell(ctx);
            return reply(());
        }
        "folder" => return open_folder(ctx),
        "install" => {
            let Which { id } = input(value)?;
            job::start(ctx, "neural.install", move |ctx, ui| {
                told(get::package(&Kit::of(ctx), ui, id, false)?)
            })?
        }
        "needed" => job::start(ctx, "neural.needed", |ctx, ui| {
            let mut is_done = true;
            for id in [Id::Suite, Id::Mochi, Id::Xess] {
                let kit = Kit::of(ctx);
                if !kit.has(id) {
                    is_done &= get::package(&kit, ui, id, false)?;
                    tell(ctx);
                }
            }
            told(is_done)
        })?,
        "xess" => job::start(ctx, "neural.xess", |ctx, ui| {
            let (kit, ready) = (Kit::of(ctx), text!("neural.xessReady"));
            match kit.request(ui, &Bits, Id::Xess)? {
                true => ui.say(Kind::Info, vec![ready]),
                false => ui.say(Kind::Warning, vec![text!("neural.xessFailed")]),
            }
            Ok(None)
        })?,
        "anr" => job::start(ctx, "neural.anr", |ctx, ui| {
            let kit = Kit::of(ctx);
            match kit.has_anr() || kit.request(ui, &Bits, Id::Anr)? {
                true => ui.say(Kind::Info, vec![text!("neural.anrReady")]),
                false => ui.say(Kind::Warning, vec![text!("neural.anrFailed")]),
            }
            Ok(None)
        })?,
        _ => return Err(Refusal::Unknown),
    };
    Ok(id.into())
}

/// The player was told what went wrong; the window only has to know that it did.
fn told(is_done: bool) -> Done<Option<Text>> {
    is_done.then_some(None).ok_or(Stop::Cancelled)
}

fn open_folder(ctx: &Ctx) -> Reply {
    let folder = Kit::of(ctx).amdnr;
    fs::create_dir_all(&folder)?;
    match open::folder(&folder) {
        Ok(()) => reply(()),
        Err(_) => Err(Refusal::Failed {
            lines: vec![text!("app.openFailed")],
        }),
    }
}

#[cfg(test)]
mod tests;
