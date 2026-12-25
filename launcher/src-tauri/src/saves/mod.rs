//! Save games: where they are, save profiles, copies, backups and imports. Nothing here may lose a save.
//!
//! Folders, names and records are those of `jaxe.ps1`, so both launchers can be used in turn. Below
//! `%LOCALAPPDATA%\jaxe`, or the folder of a save profile: `data\<title>\{saves,storage}` and
//! `backups\<title>\{save-<time>,auto\save-<time>}\{saves,storage,no-storage}`.

mod backup;
mod import;
mod migrate;
mod portable;
mod profiles;
mod slots;
mod sources;
mod swap;
mod tools;
mod tree;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;

use crate::actions::Reply;
use crate::ctx::Ctx;
use crate::text;
use crate::text::Text;
use crate::title;
use crate::ui::{Done, Ui};

/// The saves of one profile and title. Work keeps the one it began with, also when the other launcher changes the
/// active profile meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    data: PathBuf,
    backups: PathBuf,
    title: String,
}

impl Place {
    /// The title's folder, `$here`.
    fn here(&self) -> PathBuf {
        self.data.join(&self.title)
    }

    fn saves(&self) -> PathBuf {
        self.here().join("saves")
    }

    /// The account's folder below `saves`.
    fn account(&self) -> PathBuf {
        account_of(&self.title).split('\\').collect()
    }

    /// The backups made before each start.
    fn auto(&self) -> PathBuf {
        self.backups.join(&self.title).join("auto")
    }
}

/// `Set-Title $s.GameDir` before work on saves: the active profile and the game's title, with the data of an older
/// install brought over.
fn place(ctx: &Ctx) -> Done<Place> {
    let profile = profiles::active(&ctx.install)?;
    let title = title::current(&ctx.install, &ctx.settings()).map(|(_, title)| title.id);
    let title = title.filter(|id| !id.is_empty());
    let title = title.ok_or_else(|| text!("save.pickGame"))?;
    initialize_title(ctx, &title)?;
    Ok(Place {
        data: profile.data,
        backups: profile.backups,
        title,
    })
}

/// Saves are only changed while the game is closed. `why` tells the player to close it.
fn closed(why: Text) -> Done {
    if runs() { Err(why.into()) } else { Ok(()) }
}

#[cfg(not(test))]
fn runs() -> bool {
    let engines = [
        "jaxe.exe",
        "jaxe-rx6000.exe",
        "jaxe-rx6000-auto.exe",
        "jaxe-irradiance-limit.exe",
    ];
    !crate::process::running(&engines).is_empty()
}

#[cfg(test)]
use tests::runs;

/// `$DataRoot`: the data folder of the active save profile.
pub fn data_root(ctx: &Ctx) -> PathBuf {
    profiles::folders(&ctx.install).data
}

/// `$BackupRoot` of the active save profile.
pub fn backup_root(ctx: &Ctx) -> PathBuf {
    profiles::folders(&ctx.install).backups
}

/// `Get-ActiveIdentity`: `default` or the id of a save profile. Empty when the record cannot be read.
pub fn active_identity(ctx: &Ctx) -> String {
    profiles::active_id(&ctx.install)
}

/// The active save profile's name, `$IdentityName`. Empty when it is not available.
pub fn identity_name(ctx: &Ctx) -> String {
    profiles::active(&ctx.install)
        .map(|p| p.name)
        .unwrap_or_default()
}

/// `Set-SaveIdentity`: checks the active profile, and with `persist` makes `id` the active one.
pub fn set_identity(ctx: &Ctx, id: &str, persist: bool) -> Done {
    profiles::set(&ctx.install, id, persist)
}

/// `Get-IdentityList`, for `JAXE_SAVE_IDENTITIES`. Empty when the active profile is not available.
pub fn identity_list(ctx: &Ctx) -> String {
    profiles::list(&ctx.install).unwrap_or_default()
}

/// `Get-SaveAccount`: the account's folder name in the saves.
pub fn account(ctx: &Ctx) -> String {
    let title = title::current(&ctx.install, &ctx.settings());
    account_of(&title.map(|(_, title)| title.id).unwrap_or_default())
}

fn account_of(title: &str) -> String {
    let title = title.to_ascii_lowercase();
    format!(r"0009000000000001\00000000-0000-0000-0000-0000{title}")
}

/// `Initialize-TitleData`: brings the data of an older install over once. Called when a game folder is first used.
pub fn initialize_title(ctx: &Ctx, title_id: &str) -> Done {
    let plain = !title_id.is_empty() && title_id.bytes().all(|b| b.is_ascii_hexdigit());
    // The older installs know no profiles: what they have belongs to the default one.
    if !plain || active_identity(ctx) != profiles::DEFAULT {
        return Ok(());
    }
    let legacy = ctx.install.root.join("data").join(title_id);
    migrate::bring(&legacy, &data_root(ctx).join(title_id))
}

/// `Install-BundledSave`: the save that skips the intro, for a player without any. A start goes on without it.
pub fn install_bundled(ctx: &Ctx) -> Done {
    if title::current(&ctx.install, &ctx.settings()).is_some_and(|(_, title)| !title.id.is_empty())
    {
        import::bundled(&place(ctx)?, &ctx.install.root)?;
    }
    Ok(())
}

/// `Backup-LaunchSave`: a copy of the saves before each start. An error is a warning, the start goes on.
pub fn backup_before_start(ctx: &Ctx) -> Done {
    if title::current(&ctx.install, &ctx.settings()).is_some_and(|(_, title)| !title.id.is_empty())
    {
        backup::before_start(&place(ctx)?)?;
    }
    Ok(())
}

/// `Initialize-BenchmarkSave`: a verified copy of the benchmark's save in `data`, a new folder. The error is the one to
/// show.
pub fn initialize_benchmark(ctx: &Ctx, data: &Path) -> Done {
    let made = place(ctx).and_then(|place| backup::benchmark(&place, &ctx.install.root, data));
    made.map_err(|_| text!("saves.benchmark").into())
}

/// `-PortableSave`: `Show-PortableSave`.
pub fn portable(ctx: &Arc<Ctx>, ui: &dyn Ui, restore: bool) -> Done {
    portable::ask(&place(ctx)?, ui, restore)
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    tools::action(ctx, name, value)
}

// At the end: tests/texts.test.mjs passes over what follows.
#[cfg(test)]
mod parity;
#[cfg(test)]
pub(crate) mod tests;
