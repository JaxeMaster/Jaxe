//! Flicker protection: a small change of shadows or lighting for Radeon cards that is tried for one game, kept for
//! one setup, or always used.

use serde::{Deserialize, Serialize};

use super::session::Session;
use crate::hardware::{Gen, Hardware};
use crate::launch::Plan;
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    /// Nothing is changed.
    Base,
    /// For the next game only.
    Trial,
    Saved,
    Aggressive,
}

impl State {
    /// As the log and the texts name it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Base => "base",
            Self::Trial => "trial",
            Self::Saved => "saved",
            Self::Aggressive => "aggressive",
        }
    }
}

/// What can be tried with these settings on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    /// The setup it is for: card, engine, console, change.
    pub key: String,
    pub action: &'static str,
    /// The game's own settings it changes.
    pub changes: Vec<(&'static str, &'static str)>,
    pub state: State,
}

/// `Get-FlickerPlan`. `trial`: the key of the test the player asked for.
pub fn test(hw: &Hardware, s: &Settings, launch: &Plan, trial: Option<&str>) -> Option<Test> {
    let console = launch.cmd.get(1)?;
    let is = |name: &str| console.eq_ignore_ascii_case(name);
    let generation = generation(hw.generation)?;
    if launch.flicker_engine.is_empty()
        || launch.env.text("JAXE_RADEON_LIGHTING") == "1"
        || hw.gpu.is_empty()
        || !["series-s", "series-x", "ps5-pro"].into_iter().any(is)
    {
        return None;
    }
    let pick = |key: &str| without_star(s.get(key));
    let follows = |key: &str| pick(key).eq_ignore_ascii_case("Profile");
    let game = |key: &str, value: &str| launch.game.text(key).eq_ignore_ascii_case(value);
    let sun = pick("D_rt_directional_shadows");

    // Low GI can flicker even with a still camera and either RT sun setting. Ultra reflections force High in the
    // engine, regardless of the stored pick.
    let (action, changes) =
        if game("global_illumination_quality", "low") && !game("full_size_reflections", "on") {
            ("gi", vec![("global_illumination_quality", "medium")])
        } else if is("series-s") {
            return None;
        } else if !follows("D_rt_directional_shadows") {
            // Only an explicit test or a confirmed result may release a manual pick.
            ("reset", vec![("rt_directional_shadows", "default")])
        } else if is("ps5-pro") {
            let sun = ("rt_directional_shadows", "low");
            // Mirrors the RX 6000/7000 sun rule without changing the Pro console, GI, BVH or an explicit regular
            // Shadows choice.
            if hw.generation != Gen::Rdna4 && follows("D_directional_shadow_quality") {
                ("both", vec![sun, ("directional_shadow_quality", "medium")])
            } else {
                ("sun", vec![sun])
            }
        } else if follows("D_rt_dynamic_shadows") {
            // Series X already owns the sun value. Isolates moving shadows instead.
            ("moving", vec![("rt_dynamic_shadows", "off")])
        } else {
            return None;
        };

    // Only the current engine with bundled shaders is eligible. A different adapter, console or sun choice must not
    // inherit the previous experiment.
    let gpu: String = hw.gpu.chars().filter(char::is_ascii_alphanumeric).collect();
    if gpu.is_empty() {
        return None;
    }
    let (vram, engine) = (hw.vram_gb, &launch.flicker_engine);
    let key = format!("v1-{gpu}-{generation}-{vram}-{engine}-{console}-{action}-{sun}");
    let aggressive = s.is("FlickerProtection", "Aggressive");
    let state = if !aggressive && !s.is("FlickerProtection", "Auto") {
        State::Off
    } else if saved_keys(s).any(|k| k.eq_ignore_ascii_case(&key)) {
        State::Saved
    } else if trial.is_some_and(|k| k.eq_ignore_ascii_case(&key)) {
        State::Trial
    } else if aggressive && action != "reset" {
        State::Aggressive
    } else {
        State::Base
    };
    Some(Test {
        key,
        action,
        changes,
        state,
    })
}

fn without_star(value: &str) -> &str {
    value.strip_prefix('★').map_or(value, str::trim_start)
}

fn generation(generation: Gen) -> Option<&'static str> {
    match generation {
        Gen::Rdna2 => Some("RDNA2"),
        Gen::Rdna3 => Some("RDNA3"),
        Gen::Rdna35 => Some("RDNA3.5"),
        Gen::Rdna4 => Some("RDNA4"),
        Gen::Polaris | Gen::Other => None,
    }
}

fn saved_keys(s: &Settings) -> impl Iterator<Item = &str> {
    s.get("FlickerSaved").split(';').filter(|k| !k.is_empty())
}

/// `FlickerSaved` without this key, and with it at the end again when `keep`.
fn saved_with(s: &Settings, key: &str, keep: bool) -> String {
    let others = saved_keys(s).filter(|k| !k.eq_ignore_ascii_case(key));
    let all: Vec<_> = others.chain(keep.then_some(key)).collect();
    all.join(";")
}

/// `Set-FlickerPlan`: puts the change into the plan. Returns the line for the log of the start.
pub fn apply(test: Option<&Test>, launch: &mut Plan) -> Option<String> {
    let test = test.filter(|t| t.state != State::Off)?;
    if test.state != State::Base {
        for (name, value) in &test.changes {
            launch.game.set(name, value);
        }
    }
    Some(format!("shadowTest={} {}", test.key, test.state.name()))
}

/// What the player can do with the test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    Try,
    Keep,
    Cancel,
    Undo,
}

/// The card on the Fixes page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Card {
    /// `Auto`, `Off` or `Aggressive`.
    pub mode: &'static str,
    /// The setup in a few words, when there is a test for it.
    pub generation: Option<&'static str>,
    pub console: Option<&'static str>,
    /// The end of the key of a text: `shadow.<state>`.
    pub state: &'static str,
    /// The same for what would change.
    pub action: Option<&'static str>,
    pub acts: Vec<Act>,
    /// Which test is shown. Comes back with the player's choice, so that it cannot meet another one.
    pub key: Option<String>,
    /// The last game gave a reason to look here.
    pub news: bool,
}

/// `Update-FlickerCard`. `None`: not for this card.
pub fn card(
    hw: &Hardware,
    s: &Settings,
    launch: &Plan,
    test: Option<&Test>,
    last: Option<&Session>,
) -> Option<Card> {
    if !hw.is_amd {
        return None;
    }
    let mode = ["Auto", "Off", "Aggressive"]
        .into_iter()
        .find(|m| s.is("FlickerProtection", m))
        .unwrap_or("Auto");
    let mut card = Card {
        mode,
        generation: test.and_then(|_| generation(hw.generation)),
        console: test.and_then(|_| console_name(launch.cmd.get(1)?)),
        state: "disabled",
        action: None,
        acts: vec![],
        key: test.map(|t| t.key.clone()),
        news: false,
    };
    if mode == "Off" {
        return Some(card);
    }
    let Some(test) = test else {
        card.state = "unavailable";
        return Some(card);
    };
    card.action = Some(test.action);
    let last = last.filter(|l| l.key.eq_ignore_ascii_case(&test.key));
    (card.state, card.acts) = match test.state {
        State::Base if last.is_some_and(Session::was_trial) => {
            ("tested", vec![Act::Try, Act::Keep])
        }
        State::Base if last.is_some_and(|l| l.repeated_dips) => ("detected", vec![Act::Try]),
        State::Base => ("base", vec![Act::Try]),
        State::Trial => ("trial", vec![Act::Cancel]),
        State::Saved => ("saved", vec![Act::Undo]),
        State::Aggressive | State::Off => ("forcing", vec![]),
    };
    card.news = matches!(card.state, "tested" | "detected");
    Some(card)
}

/// A button of the card.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Choice {
    Auto,
    Off,
    Aggressive,
    #[serde(rename = "try")]
    Try,
    #[serde(rename = "keep")]
    Keep,
    #[serde(rename = "cancel")]
    Cancel,
    #[serde(rename = "undo")]
    Undo,
}

/// What a choice does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changes: Vec<(&'static str, String)>,
    /// The test for the next game from now on, if that changes.
    pub trial: Option<Option<String>>,
}

/// `Invoke-FlickerChoice`. `shown`: the key of the test the player saw. When it is another one by now, nothing happens
/// but the card shows it.
pub fn choose(
    choice: Choice,
    shown: Option<&str>,
    s: &Settings,
    test: Option<&Test>,
    last: Option<&Session>,
) -> Outcome {
    let mode = |mode: &str| ("FlickerProtection", mode.to_owned());
    let switch_to = |to: &str| Outcome {
        changes: vec![mode(to)],
        trial: Some(None),
    };
    let test = test.filter(|t| Some(t.key.as_str()) == shown && t.state != State::Off);
    let mut outcome = Outcome::default();
    match (choice, test) {
        (Choice::Auto, _) => return switch_to("Auto"),
        (Choice::Off, _) => return switch_to("Off"),
        (Choice::Aggressive, _) => return switch_to("Aggressive"),
        (_, None) => {}
        (Choice::Try, Some(test)) => outcome.trial = Some(Some(test.key.clone())),
        (Choice::Cancel, _) => outcome.trial = Some(None),
        (Choice::Keep, Some(test)) => {
            if last.is_some_and(|l| l.was_trial() && l.key.eq_ignore_ascii_case(&test.key)) {
                let saved = saved_with(s, &test.key, true);
                outcome.changes = vec![("FlickerSaved", saved)];
            }
        }
        (Choice::Undo, Some(test)) => {
            // Returning to the original settings must also stop forced tests.
            let saved = saved_with(s, &test.key, false);
            outcome.changes = vec![("FlickerSaved", saved), mode("Auto")];
        }
    }
    outcome
}

fn console_name(console: &str) -> Option<&'static str> {
    match console.to_ascii_lowercase().as_str() {
        "series-s" => Some("Series S"),
        "series-x" => Some("Series X"),
        "ps5-pro" => Some("PS5 Pro"),
        _ => None,
    }
}
