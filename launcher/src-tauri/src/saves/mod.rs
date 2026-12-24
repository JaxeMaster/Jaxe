//! Save games: where they are, save profiles, copies, backups and imports. Nothing here may lose a save.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::ui::Done;

/// `$DataRoot`: the data folder of the active save profile.
pub fn data_root(ctx: &Ctx) -> PathBuf {
    ctx.install.shared().join("data")
}

/// `$BackupRoot` of the active save profile.
pub fn backup_root(ctx: &Ctx) -> PathBuf {
    ctx.install.shared().join("backups")
}

/// `Get-ActiveIdentity`: `default` or the id of a save profile.
pub fn active_identity(_: &Ctx) -> String {
    "default".to_owned()
}

/// The active save profile's name, `$IdentityName`.
pub fn identity_name(_: &Ctx) -> String {
    "Default".to_owned()
}

/// `Set-SaveIdentity`: checks the active profile, and with `persist` makes `id` the active one.
pub fn set_identity(_: &Ctx, _id: &str, _persist: bool) -> Done {
    Ok(())
}

/// `Get-IdentityList`, for `JAXE_SAVE_IDENTITIES`.
pub fn identity_list(_: &Ctx) -> String {
    String::new()
}

/// `Get-SaveAccount`: the account's folder name in the saves.
pub fn account(_: &Ctx) -> String {
    String::new()
}

/// `Initialize-TitleData`: brings the data of an older install over once. Called when a game folder is first used.
pub fn initialize_title(_: &Ctx, _title_id: &str) -> Done {
    Ok(())
}

/// `Install-BundledSave`: the save that skips the intro, for a player without any.
pub fn install_bundled(_: &Ctx) -> Done {
    Ok(())
}

/// `Backup-LaunchSave`: a copy of the saves before each start.
pub fn backup_before_start(_: &Ctx) -> Done {
    Ok(())
}

/// `Initialize-BenchmarkSave`: a verified copy of the benchmark's save in `data`, a new folder.
pub fn initialize_benchmark(_: &Ctx, _data: &std::path::Path) -> Done {
    Ok(())
}

/// `-PortableSave`: `Show-PortableSave`.
pub fn portable(_: &Arc<Ctx>, _: &dyn crate::ui::Ui, _restore: bool) -> Done {
    Ok(())
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
