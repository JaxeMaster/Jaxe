//! What each card of the Fixes page shows: `Test-Fix` and `Update-FixRows`.

use serde::Serialize;

use super::switches;
use crate::hardware::{Gen, Hardware};
use crate::launch::Plan;
use crate::schema::{Fix, schema};
use crate::settings::Settings;
use crate::text;
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Not for this card or engine.
    Unavailable,
    /// On without the player's doing.
    Auto,
    On,
    Off,
}

/// What the main button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    Apply,
    Disable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row {
    pub key: &'static str,
    pub state: State,
    /// The next start has it.
    pub on: bool,
    pub act: Option<Act>,
    /// Something of it is saved and can be taken out.
    pub reset: bool,
    /// Its card has no use on this PC.
    pub hidden: bool,
    /// Switches of the player's own it overrides.
    pub ignored: Vec<String>,
}

/// What the page shows, and the number at its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct List {
    pub rows: Vec<Row>,
    pub applied: usize,
}

/// What the cards depend on.
pub struct Now<'a> {
    pub settings: &'a Settings,
    pub hardware: &'a Hardware,
    pub plan: &'a Plan,
    /// `Test-OldEngine`.
    pub old_engine: bool,
    /// The variable `LARP_ASTRA_RETICLE_RELAY` of this PC, which the engine reads.
    pub relay: &'a str,
}

/// `Test-Fix`: whether the player's settings have it.
fn is_saved(fix: &Fix, s: &Settings) -> bool {
    let extra = s.get("Extra");
    fix.switches.iter().all(|(k, v)| switches::has(extra, k, v))
        && fix.settings.iter().all(|(k, on, _)| s.is(k, on))
}

/// `Test-Fix` with the switches of the next start.
fn is_on(fix: &Fix, now: &Now) -> bool {
    let env = &now.plan.env;
    let switched = |(k, v): &(String, String)| switches::holds(k, env.text(k), v);
    fix.switches.iter().all(switched)
        && fix.settings.iter().all(|(k, on, _)| now.settings.is(k, on))
}

fn row(fix: &'static Fix, now: &Now) -> Row {
    let Now { plan, .. } = now;
    let extra = now.settings.get("Extra");
    let mut saved = is_saved(fix, now.settings);
    let mut on = is_on(fix, now);
    let mut unavailable = false;
    let mut can_disable = false;
    let mut hidden = false;
    let mut ignored = vec![];
    // Whether "on" is the player's own choice, which is not always what can be reset.
    let mut own = saved;
    match fix.key.as_str() {
        "radeonLighting" => {
            unavailable = !plan.lighting_available;
            can_disable = on && plan.lighting_default;
            ignored = plan.lighting_conflicts.clone();
            saved = switches::mentions(extra, "JAXE_RADEON_LIGHTING");
        }
        "nvidiaMesh" => {
            unavailable = !plan.nvidia_mesh_available;
            can_disable = on && !unavailable;
            // A saved off switch must also be resettable after changing cards.
            saved = switches::mentions(extra, "JAXE_NVIDIA_MESH_GUARD");
            own = saved;
            hidden = unavailable && !saved;
        }
        "reticle9000" => {
            // Shows the expected Auto state without pinning a switch to this adapter.
            saved = switches::mentions(extra, "JAXE_ASTRA_RETICLE_RELAY");
            own = saved;
            unavailable = !relay_fits(now);
            let mode = if saved {
                plan.env.text("JAXE_ASTRA_RETICLE_RELAY")
            } else {
                now.relay
            };
            on = !unavailable && is_relay_on(mode);
        }
        _ => {}
    }
    Row {
        key: &fix.key,
        state: match (unavailable, on, own) {
            (true, ..) => State::Unavailable,
            (_, true, false) => State::Auto,
            (_, true, true) => State::On,
            _ => State::Off,
        },
        on,
        act: match (unavailable || (on && !can_disable), can_disable) {
            (true, _) => None,
            (_, true) => Some(Act::Disable),
            _ => Some(Act::Apply),
        },
        reset: saved,
        hidden,
        ignored,
    }
}

/// Whether the engine can try the known sights by itself.
fn relay_fits(now: &Now) -> bool {
    let env = &now.plan.env;
    let leave_out = env.text("JAXE_AMD_LEAVE_OUT").trim();
    now.hardware.is_amd
        && matches!(
            now.hardware.generation,
            Gen::Rdna2 | Gen::Rdna3 | Gen::Rdna4
        )
        && !now.old_engine
        && env.text("JAXE_HOST_MAX_WAVE") != "32"
        && (leave_out.is_empty() || leave_out.eq_ignore_ascii_case("default"))
}

fn is_relay_on(mode: &str) -> bool {
    ["", "auto", "1", "on", "true", "yes", "extended"]
        .iter()
        .any(|on| mode.trim().eq_ignore_ascii_case(on))
}

/// `Update-FixRows`.
pub fn list(now: &Now) -> List {
    let counts = |fix: &&Fix| {
        (fix.key != "nvidiaMesh" || now.plan.nvidia_mesh_available) && is_saved(fix, now.settings)
    };
    List {
        rows: schema().fixes.iter().map(|fix| row(fix, now)).collect(),
        applied: schema().fixes.iter().filter(counts).count(),
    }
}

/// What a click changes in the settings, and what the player is told about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub changes: Vec<(&'static str, String)>,
    pub said: Option<Text>,
}

/// The main button: puts a fix in, or its off switch when the next start would have it.
pub fn apply(fix: &'static Fix, s: &Settings, plan: &Plan) -> Edit {
    let turn_off = |name: &str| {
        let on = plan.env.text(name) == "1";
        on.then(|| vec![("Extra", switches::with(s.get("Extra"), name, "0"))])
    };
    if fix.key == "nvidiaMesh"
        && let Some(changes) = turn_off("JAXE_NVIDIA_MESH_GUARD")
    {
        return Edit {
            changes,
            said: None,
        };
    }
    if fix.key == "radeonLighting"
        && let Some(changes) = turn_off("JAXE_RADEON_LIGHTING")
    {
        return Edit {
            changes,
            said: Some(text!("ui.fixDisabled")),
        };
    }
    Edit {
        changes: changes(fix, s, true),
        said: Some(text!("ui.fixApplied")),
    }
}

/// The Reset button.
pub fn reset(fix: &'static Fix, s: &Settings) -> Edit {
    Edit {
        changes: changes(fix, s, false),
        said: Some(match fix.key.as_str() {
            "radeonLighting" | "nvidiaMesh" => text!("ui.resetSetting"),
            _ => text!("ui.fixReset"),
        }),
    }
}

/// `Add-ExtraSwitch`, `Remove-ExtraSwitch` or `Set-FixSetting` for all of a fix.
fn changes(fix: &'static Fix, s: &Settings, on: bool) -> Vec<(&'static str, String)> {
    let switch = if on {
        switches::with
    } else {
        switches::without
    };
    let pick = |(key, with, without): &'static (String, String, String)| {
        (key.as_str(), if on { with } else { without }.clone())
    };
    let mut changes: Vec<_> = fix.settings.iter().map(pick).collect();
    if !fix.switches.is_empty() {
        let extra = s.get("Extra").to_owned();
        let all = fix.switches.iter();
        changes.push((
            "Extra",
            all.fold(extra, |extra, (k, v)| switch(&extra, k, v)),
        ));
    }
    changes
}
