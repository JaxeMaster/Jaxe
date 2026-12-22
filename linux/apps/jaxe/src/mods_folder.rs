//! The mods folder `title.mods` names, as a start sees it: whether it loads anything.
use std::path::Path;

use jaxe_runtime::mods::discover_packages;

/// Returns whether any mod is enabled and ready to load from `mods`.
pub fn has_enabled_mods(mods: Option<&Path>) -> bool {
    mods.is_some_and(|root| !discover_packages(root).load_order.is_empty())
}
