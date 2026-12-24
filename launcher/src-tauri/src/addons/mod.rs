//! Add-ons that load into the game: VISE, FasterMP, Kerosene, the Agility SDK, the mod catalogue, the radio, the mods
//! folder.

use std::sync::Arc;

use serde_json::Value;

use crate::actions::{Refusal, Reply};
use crate::ctx::Ctx;
use crate::launch::Menus;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::ui::{Done, Ui};

/// What a start needs to know about the add-ons it set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub menus: Menus,
    /// The mod menu was wanted and possible, whether or not it could be set up: `$viseOn`.
    pub vise_wanted: bool,
}

/// The part of `Start-Game` from `Remove-OldMods` to `Get-Agility`. Says itself what could not be set up.
/// `Err(Stop::Cancelled)` when nothing should start.
pub fn prepare(_: &Arc<Ctx>, _: &dyn Ui, _: &Settings) -> Done<Prepared> {
    let menus = Menus {
        vise: false,
        kerosene: false,
    };
    Ok(Prepared {
        menus,
        vise_wanted: false,
    })
}

/// `Set-StoryQuicksave`, once the engine's switches are known.
pub fn set_story_quicksave(_: &Ctx, _env: &mut Pairs, _: &Settings, _vise_wanted: bool) {}

/// `Get-ViseInfo`: the mod menu's lines for the log.
pub fn vise_info(_: &Ctx, _deployed: bool) -> Vec<String> {
    vec![]
}

/// `Remove-OldMods`: takes away files of older versions.
pub fn remove_old_mods(_: &Ctx) {}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(_: &Arc<Ctx>) {}

pub fn action(_: &Arc<Ctx>, _: &str, _: Value) -> Reply {
    Err(Refusal::Unknown)
}
