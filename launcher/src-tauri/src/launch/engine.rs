//! What the engine a plan is for can do. Which one that is, `start::select_engine` says.

use crate::hardware::Hardware;
use crate::hardware::engine::{LENS, knows};
use crate::install::Install;
use crate::settings::Settings;
pub use crate::start::runs_old_engine as is_old;
pub use crate::start::select_engine as select;
use crate::start::wants_package;

use super::Run;

/// `Test-Rx6000Package`. The newest engine can use its shaders too.
pub fn has_rx6000_package(install: &Install, hw: &Hardware, s: &Settings, run: Run) -> bool {
    wants_package(hw, s, run) && install.has_rx6000_engine()
}

/// `Get-LensEffectsIssue` has nothing to say: the engine that starts can do the lens effects.
pub fn can_use_lens_effects(install: &Install, hw: &Hardware, s: &Settings, run: Run) -> bool {
    !s.is("Engine", "RX 6000 build") && knows(&select(install, hw, s, run), LENS)
}
