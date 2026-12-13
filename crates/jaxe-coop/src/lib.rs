//! Co-op for the title: a second player's character shown in this player's
//! world, with the host's clock and weather. Off unless `JAXE_COOP=1`, or
//! `standby`, or co-op's own `settings.ini` says `start=on` or `standby`
//! ([`config`] lists every setting; [`control`] is what a menu drives).
//!
//! It stands on its own: its own address table ([`table`], checked against
//! the title's code at start), its own way to call the game's script natives
//! ([`natives`]), its own hook in the title (`game`), and its own UDP layer
//! ([`net`], [`session`], [`proto`]). It shares nothing with Menyoo and runs
//! with or without it.
//!
//! Stage 1: each side sends where its character is 20 times a second; the
//! other side shows it as a ped of the same model, placed every frame at a
//! position read 100 ms in the past between two updates ([`smooth`]). Nothing
//! else of the world is shared: each game keeps its own traffic, peds and
//! story.

pub mod blips;
pub mod clock;
pub mod config;
pub mod control;
pub mod crowd;
pub mod ctl;
pub mod debug;
pub mod elect;
pub mod entry;
pub mod events;
pub mod host;
pub mod natives;
pub mod net;
pub mod owner;
pub mod pool;
pub mod proto;
pub mod puppet;
pub mod reckon;
pub mod reliable;
pub mod report;
pub mod screen;
pub mod session;
pub mod smooth;
pub mod speech;
pub mod stats;
pub mod table;
pub mod timing;
pub mod ui;

#[cfg(windows)]
mod game;
mod trace;

use std::sync::OnceLock;

static CONFIG: OnceLock<Option<config::Config>> = OnceLock::new();
static MODE: OnceLock<control::Start> = OnceLock::new();

/// What this run does with co-op: `JAXE_COOP` when set, else `start` of `settings.ini`
/// (read here, once, for [`control`]).
fn mode() -> control::Start {
    *MODE.get_or_init(|| {
        let settings = control::init(dir().map(|d| d.join(control::FILE)));
        settings.start_with(std::env::var("JAXE_COOP").ok().as_deref())
    })
}

/// Whether co-op is loaded in this run (hosting or joining at once, or in standby).
pub fn on() -> bool {
    mode() != control::Start::Off
}

/// Loaded without a socket: the menu hosts or joins.
pub(crate) fn standby() -> bool {
    mode() == control::Start::Standby
}

/// Reads the settings, before the title is loaded. Off, nothing happens.
pub fn start() {
    CONFIG.get_or_init(|| {
        if !on() {
            return None;
        }
        // A variable set wins; else the menu's file; else the default.
        let settings = control::settings();
        let get = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| settings.var(name))
        };
        let config = match config::Config::from(&get) {
            // In standby the role and address come with Host or Join: a guest's missing address is not an error yet.
            Err(_) if standby() => config::Config::from(&|name: &str| {
                if name == "JAXE_COOP_ROLE" {
                    Some("host".into())
                } else {
                    get(name)
                }
            }),
            other => other,
        };
        match config {
            Ok(config) => {
                tracing::info!(?config, "coop: on");
                control::seed(&config);
                Some(config)
            }
            Err(why) => {
                tracing::error!("coop: off, its settings cannot be used: {why}");
                control::fail(format!("co-op is off: its settings cannot be used: {why}"));
                println!("coop           off: {why}");
                None
            }
        }
    });
}

/// Co-op's folder: `JAXE_COOP_DIR`, or `coop\` of the package (beside `bin\`).
pub(crate) fn dir() -> Option<std::path::PathBuf> {
    std::env::var_os("JAXE_COOP_DIR")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            Some(exe.parent()?.parent()?.join("coop"))
        })
}

/// The address table: `addresses.tsv` in co-op's folder when there is one,
/// else the one built in.
fn table() -> Result<(table::Table, String), String> {
    if let Some(path) = dir().map(|d| d.join("addresses.tsv"))
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let table = table::Table::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok((table, path.display().to_string()));
    }
    Ok((table::Table::parse(table::BUILT_IN)?, "built in".to_owned()))
}

/// The title is mapped at `base` and nothing of it runs yet: finds the
/// natives and puts co-op's hook in. `hash` is the title's BLAKE3 in hex.
pub fn title_mapped(base: usize, hash: &str) {
    let Some(Some(config)) = CONFIG.get() else {
        return;
    };
    let (table, from) = match table() {
        Ok(found) => found,
        Err(why) => {
            tracing::error!("coop: off, its address table cannot be used: {why}");
            control::fail(format!("co-op is off: address table: {why}"));
            println!("coop           off: address table: {why}");
            return;
        }
    };
    tracing::info!(
        table = from,
        build = table.build,
        natives = table.natives.len(),
        "coop: address table"
    );
    #[cfg(windows)]
    {
        // SAFETY: the caller's promise: the mapped title, before its threads run.
        match unsafe { game::install(base, hash, config.clone(), &table) } {
            Ok(summary) => {
                control::set_loaded(true);
                tracing::info!("coop: ready: {summary}");
                println!("coop           on: {summary}");
            }
            Err(why) => {
                control::fail(format!("co-op is off: {why}"));
                tracing::error!("coop: off: {why}");
                println!("coop           off: {why}");
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (base, hash, config, table);
    }
}
