//! Settings in and out: export, import, bindings, the portable profile, reset, the desktop shortcut.

mod bindings;
mod portable;
mod settings_file;
mod shortcut;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::actions::{Refusal, Reply, reply};
use crate::ctx::Ctx;
use crate::job;
use crate::schema::schema;
use crate::store::{SaveError, Snapshot};
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Picked, Question, Stop, Ui};

pub use portable::{export as export_profile, import as import_profile};
pub use settings_file::{apply as apply_settings, read as read_settings, write as write_settings};

/// What "Reset All Settings" leaves alone.
const KEPT: [&str; 8] = [
    "GameDir",
    "CacheDir",
    "Shortcut",
    "SmoothOnce",
    "CrashSeen",
    "Theme",
    "Language",
    "ShaderOptSeen",
];

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(ctx: &Arc<Ctx>) {
    shortcut::make_once(ctx);
}

pub fn action(ctx: &Arc<Ctx>, name: &str, _: Value) -> Reply {
    let id = match name {
        // Not jobs: both work while shaders compile, as in `$CompileSafeTools`.
        "export" => return export_settings(ctx),
        "shortcut" => return make_shortcut(ctx),
        "import" => job::start(ctx, "transfer.import", |ctx, ui| {
            import_settings(ctx, ui).map(Some)
        }),
        "exportBindings" => job::start(ctx, "transfer.exportBindings", |ctx, ui| {
            bindings::transfer(ctx, ui, false).map(|()| None)
        }),
        "importBindings" => job::start(ctx, "transfer.importBindings", |ctx, ui| {
            bindings::transfer(ctx, ui, true).map(|()| None)
        }),
        "profile" => job::start(ctx, "transfer.profile", |ctx, ui| {
            transfer_profile(ctx, ui).map(|()| None)
        }),
        "reset" => job::start(ctx, "transfer.reset", |ctx, ui| {
            reset_settings(ctx, ui).map(Some)
        }),
        _ => return Err(Refusal::Unknown),
    };
    Ok(id?.into())
}

/// The tool Export Settings.
fn export_settings(ctx: &Ctx) -> Reply {
    let picked = ctx.pick(Pick {
        what: Picked::Save,
        filter: Some(("jaxe settings", &["jaxe.ini"])),
        name: Some("my-settings.jaxe.ini".to_owned()),
        ..Pick::default()
    });
    let Some(path) = picked else {
        return Ok(Value::Null);
    };
    write_settings(&ctx.settings(), &path)?;
    reply(text!("transfer.saved", &path.display()))
}

/// The tool Import Settings.
fn import_settings(ctx: &Ctx, ui: &dyn Ui) -> Done<Text> {
    let path = ui
        .pick(Pick {
            filter: Some(("jaxe settings", &["jaxe.ini", "ini"])),
            ..Pick::default()
        })
        .ok_or(Stop::Cancelled)?;
    let now = ctx.settings();
    let accepted = settings_file::read(&path, &now, settings_file::has_mochi(ctx))?;
    if accepted.is_empty() {
        return Err(text!("transfer.nothing").into());
    }
    let next = settings_file::apply(&now, &accepted);
    settings_file::save(ctx, &now, &next)?;
    Ok(text!("transfer.loaded", &accepted.len()))
}

/// The tool Reset All Settings.
fn reset_settings(ctx: &Ctx, ui: &dyn Ui) -> Done<Text> {
    if !ui.confirm(vec![text!("msg.resetAll")]) {
        return Err(Stop::Cancelled);
    }
    let defaults: Vec<(&str, &str)> = schema()
        .defaults
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .filter(|(key, _)| !KEPT.contains(key))
        .collect();
    saved(ctx.change(&defaults))?;
    Ok(text!("msg.resetAllDone"))
}

/// The tool Create Desktop Shortcut.
fn make_shortcut(ctx: &Ctx) -> Reply {
    match shortcut::make(ctx) {
        true => reply(text!("transfer.shortcutMade")),
        false => Err(Refusal::Failed {
            lines: vec![text!("transfer.shortcutFailed")],
        }),
    }
}

/// The tool Portable Profile: `Invoke-PortableTransfer`.
pub(crate) fn transfer_profile(ctx: &Ctx, ui: &dyn Ui) -> Done {
    let label = text!("tool.Portable Profile");
    let about = text!("tooldesc.Portable Profile");
    let told = match way(ui, &label, about, ("Portable Profile", &["jaxeprofile"]))? {
        Way::Out(path) => {
            export_profile(ctx, &path)?;
            path
        }
        Way::In(path) => import_profile(ctx, &path)?,
    };
    ui.say(
        Kind::Info,
        vec![text!("transfer.done", label, &told.display())],
    );
    Ok(())
}

/// The tool Export Bindings, for tests of what must not run beside the game.
#[cfg(test)]
pub(crate) fn transfer_bindings(ctx: &Ctx, ui: &dyn Ui) -> Done {
    bindings::transfer(ctx, ui, false)
}

/// To or from a file of the player's.
pub(crate) enum Way {
    Out(PathBuf),
    In(PathBuf),
}

fn check_idle() -> Done {
    match crate::shaders::idle() {
        true => Ok(()),
        false => Err(text!("msg.repairBusy").into()),
    }
}

/// The start of `Invoke-PortableTransfer`: export or import, which file, and whether an import is one's own. The game
/// is closed before the questions and after them.
pub(crate) fn way(
    ui: &dyn Ui,
    label: &Text,
    about: Text,
    filter: (&'static str, &'static [&'static str]),
) -> Done<Way> {
    check_idle()?;
    let way = ask_way(ui, label, about, filter)?;
    check_idle()?;
    Ok(way)
}

fn ask_way(
    ui: &dyn Ui,
    label: &Text,
    about: Text,
    filter: (&'static str, &'static [&'static str]),
) -> Done<Way> {
    let answer = ui.ask(Question {
        kind: Kind::Question,
        lines: vec![label.clone(), about],
        buttons: vec![
            text!("portable.out"),
            text!("portable.in"),
            text!("ui.btn.Cancel"),
        ],
    });
    let what = match answer {
        Some(0) => Picked::Save,
        Some(1) => Picked::Open,
        _ => return Err(Stop::Cancelled),
    };
    let filter = Some(filter);
    let path = ui
        .pick(Pick {
            what,
            filter,
            ..Pick::default()
        })
        .ok_or(Stop::Cancelled)?;
    if what == Picked::Save {
        // Another copy is never replaced: the player may have picked a backup by mistake.
        return match path.exists() {
            true => Err(text!("bindings.exists").into()),
            false => Ok(Way::Out(path)),
        };
    }
    if !sure(ui, text!("portable.confirm")) {
        return Err(Stop::Cancelled);
    }
    Ok(Way::In(path))
}

/// A warning with Yes and No. Closing it is a No.
pub(crate) fn sure(ui: &dyn Ui, line: Text) -> bool {
    ui.ask(Question {
        kind: Kind::Warning,
        lines: vec![line],
        buttons: vec![text!("ui.btn.Yes"), text!("ui.btn.No")],
    }) == Some(0)
}

/// A name nothing else has: 32 hexadecimal digits, as `NewGuid().ToString('N')` makes them.
pub(crate) fn new_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let seed = format!(
        "{:?} {} {next}",
        now.unwrap_or_default(),
        std::process::id()
    );
    let hash = Sha256::digest(seed.as_bytes());
    hash.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// What the engine said, in its own words.
pub(crate) fn plain(output: &[u8]) -> Text {
    text!("transfer.engine", String::from_utf8_lossy(output).trim())
}

/// What a job says when `jaxe.ini` could not be written.
pub(crate) fn saved(result: Result<Snapshot, SaveError>) -> Done {
    match result {
        Ok(_) => Ok(()),
        Err(SaveError::Refused) => Err(text!("app.saveRefused").into()),
        Err(SaveError::Missing) => Err(text!("app.missing").into()),
        Err(SaveError::Busy) => Err(text!("app.saveBusy").into()),
        Err(SaveError::Failed) => Err(text!("app.saveFailed").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use crate::ui::Script;

    #[test]
    fn a_reset_puts_back_everything_but_folders_and_taste() {
        let t = testing::ctx("transfer-reset");
        t.file(
            "jaxe/jaxe.ini",
            "Theme=Gold\r\nLanguage=Deutsch\r\nGameDir=C:\\Games\\Title\r\nCacheDir=D:\\jaxe-cache\r\n\
             Shortcut=Made\r\nTesterKey=synthetic\r\nExtra=JAXE_A=1\r\nResolution=4K\r\nUltrawide=3440x1440 (21:9)\r\n",
        );
        let told = reset_settings(&t, &Script::answering(&[Some(0)])).unwrap();
        assert_eq!(told, text!("msg.resetAllDone"));
        let s = t.settings();
        for (key, value) in [
            ("Theme", "Gold"),
            ("Language", "Deutsch"),
            ("GameDir", "C:\\Games\\Title"),
            ("CacheDir", "D:\\jaxe-cache"),
            ("Shortcut", "Made"),
        ] {
            assert_eq!(s.get(key), value, "{key}");
        }
        for (key, value) in &schema().defaults {
            assert!(
                KEPT.contains(&key.as_str()) || s.get(key) == value,
                "{key}: {}",
                s.get(key)
            );
        }
    }

    #[test]
    fn a_reset_that_is_not_confirmed_changes_nothing() {
        let t = testing::ctx("transfer-no-reset");
        let ini = t.file("jaxe/jaxe.ini", "Theme=Gold\r\nResolution=4K\r\n");
        for answer in [Some(1), None] {
            let end = reset_settings(&t, &Script::answering(&[answer]));
            assert_eq!(end, Err(Stop::Cancelled));
        }
        assert_eq!(
            std::fs::read_to_string(ini).unwrap(),
            "Theme=Gold\r\nResolution=4K\r\n"
        );
    }

    #[test]
    fn an_export_never_goes_over_a_file_and_an_import_asks_first() {
        let t = testing::ctx("transfer-way");
        let there = t.file("own.jaxeprofile", "mine");
        let ask = |answers: &[Option<usize>]| {
            let ui = Script::answering(answers);
            ui.files.lock().unwrap().push(there.clone());
            way(
                &ui,
                &text!("tool.Portable Profile"),
                text!("app.ok"),
                ("x", &["x"]),
            )
        };
        assert!(matches!(ask(&[Some(0)]), Err(Stop::Failed(l)) if l == [text!("bindings.exists")]));
        assert!(matches!(ask(&[Some(1), Some(1)]), Err(Stop::Cancelled)));
        assert!(matches!(ask(&[Some(1), Some(0)]), Ok(Way::In(p)) if p == there));
        for closed in [Some(2), None] {
            assert!(matches!(ask(&[closed]), Err(Stop::Cancelled)));
        }
    }
}
