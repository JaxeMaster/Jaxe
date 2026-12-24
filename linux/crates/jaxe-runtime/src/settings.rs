use std::path::PathBuf;

use jaxe_core::config::Installed;
use jaxe_core::paths::Place;

use crate::script_hook::Script;

#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// Frame generation is on: the script hook reads the title's camera for it.
    pub frame_generation: bool,
    pub asi: Option<Place>,
    pub discord: bool,
    pub script: Option<Script>,
    pub benchmark_session: Option<Place>,
    pub geometry_probe: Option<Place>,
    pub geometry_probe_verify_candidates: bool,
}

/// Host session identity and completed export states.
#[derive(Debug, serde::Deserialize)]
pub struct SessionView {
    pub session_id: String,
    pub route_path: PathBuf,
    pub runs: Vec<SessionRun>,
}

#[derive(Debug, serde::Deserialize)]
pub struct SessionRun {
    pub run_id: String,
    pub state: SessionRunState,
    pub path: Option<PathBuf>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRunState {
    Saving,
    Saved,
    Failed,
}

static SETTINGS: Installed<Settings> = Installed::new();

pub fn install(settings: Settings, title: jaxe_game::settings::Settings) {
    jaxe_game::settings::install(title);
    jaxe_loader::install(jaxe_loader::ImageServices {
        register_tls: settings.asi.as_ref().is_some_and(|path| !path.as_os_str().is_empty()),
        thread_attached: jaxe_game::table_copies::lane_taken,
        thread_detached: jaxe_game::table_copies::lane_given,
        access_fault: jaxe_game::access_fault,
        watchdog: jaxe_game::watchdog::reason,
        script_state: crate::script_hook::at_fault,
    });
    SETTINGS.install(settings);
}

/// These settings without the title's and the loader's.
#[cfg(test)]
pub(crate) fn install_alone(settings: Settings) {
    SETTINGS.install(settings);
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_install(Settings::default)
}
