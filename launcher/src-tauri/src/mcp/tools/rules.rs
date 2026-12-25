//! What the window knows about its rows: which of them do something with the other settings as they are, which choices
//! they have, and what goes with a choice. An assistant gets the same. The rules are those of `src/state/values.ts` and
//! of `rules.ts` in `src/areas/{hardware,neural}`; `parity.rs` compares them.

#[cfg(test)]
mod parity;

use std::borrow::Cow;
use std::sync::Arc;

use crate::ctx::Ctx;
use crate::hardware::engine::{Selected, selected_by};
use crate::hardware::{Gen, Hardware};
use crate::schema::{Place, schema};
use crate::settings::Settings;
use crate::text;
use crate::text::Text;

pub const NATIVE: &str = "Native Mochi";
const RX6000: &str = "RX 6000 build";

/// The keys and values to save.
pub type Changes = Vec<(&'static str, String)>;

/// The settings, and what of this PC the rows depend on.
pub struct World {
    ctx: Arc<Ctx>,
    pub settings: Settings,
    hardware: Hardware,
    engine: Selected,
}

/// Whether a row does something now.
#[derive(Debug, PartialEq, Eq)]
pub enum Use {
    Works,
    /// It is there, but cannot be picked. Why.
    NoEffect(String),
    /// The window does not have it now. Why.
    Hidden(String),
}

impl World {
    pub fn new(ctx: &Arc<Ctx>, settings: Settings) -> Self {
        Self {
            hardware: ctx.machine.for_rules(&settings),
            engine: selected_by(ctx, &settings),
            ctx: ctx.clone(),
            settings,
        }
    }

    pub fn change(&mut self, changes: &Changes) {
        for (key, value) in changes {
            self.settings.set(key, value);
        }
        self.hardware = self.ctx.machine.for_rules(&self.settings);
        self.engine = selected_by(&self.ctx, &self.settings);
    }

    fn is(&self, key: &str, value: &str) -> bool {
        self.settings.is(key, value)
    }

    fn is_native(&self) -> bool {
        self.is("AmdNrQuickNr", NATIVE)
    }

    fn is_quick(&self) -> bool {
        self.settings.on("AmdNrQuickNr")
    }

    /// What the quick setup of Neural Rendering puts in place of the player's own pick, which stays saved.
    fn quick(&self, key: &str) -> Option<&'static str> {
        if !self.is_quick() {
            return None;
        }
        match key {
            "AmdNrEnabled" => return Some("On"),
            "AmdNrRuntime" => return self.is(key, "Off").then_some("Auto"),
            _ if self.is("AmdNrQuickPreset", "Custom") => return None,
            _ => {}
        }
        let [quality, balanced, fast] = match key {
            "AmdNrFgPacing" => ["Smooth (Extra pacing)", "Auto", "Low latency"],
            "AmdNrPasses" => ["3", "2", "1"],
            "AmdNrPlacement" => [
                "After upscaling (Sharper)",
                "Before upscaling (Faster)",
                "Before upscaling (Faster)",
            ],
            "AmdNrWorkingScale" => ["100%", "85%", "67%"],
            "AmdNrFastMode" => ["Auto", "Auto", "On"],
            "AmdNrInterleave" => ["Off", "Off", "On (Faster)"],
            _ => return None,
        };
        Some(if self.is("AmdNrQuickPreset", "Quality") {
            quality
        } else if self.is("AmdNrQuickPreset", "Low latency") {
            fast
        } else {
            balanced
        })
    }

    /// Ultra reflections go with High global illumination, except in the older engine.
    fn locks_illumination(&self) -> bool {
        self.is("D_reflection_quality", "ultra") && !self.engine.old
    }

    /// `Get-LensEffectsIssue`: why the engine cannot do the lens effects.
    fn lens_issue(&self) -> Option<Text> {
        if self.is("Engine", RX6000) {
            return Some(text!("hardware.lensNewest"));
        }
        match (self.engine.lens, self.engine.old) {
            (true, _) => None,
            (false, true) => Some(text!("hardware.lensNewest")),
            (false, false) => Some(text!("hardware.lensUpdate")),
        }
    }

    /// Whether the row does something, and why it does not.
    pub fn usable(&self, place: &Place) -> Use {
        if let Some(why) = self.hidden(place) {
            return Use::Hidden(why);
        }
        self.no_effect(place.key).map_or(Use::Works, Use::NoEffect)
    }

    fn hidden(&self, place: &Place) -> Option<String> {
        match place.key {
            "StarburstStrength" | "GhostStrength" | "LensBloom" | "LensPrecision"
            | "LensExposure" => match self.lens_issue() {
                Some(issue) => Some(issue.english()),
                None => (!self.is("LensEffects", "Custom"))
                    .then(|| "Only counts with LensEffects set to Custom.".to_owned()),
            },
            "D_lens_flare_intensity" => (self.is("Engine", RX6000) || !self.engine.flare)
                .then(|| "The engine these settings start does not know this setting.".to_owned()),
            "AmdNrQuickNr" => None,
            _ if place.page == "Neural" => self.neural_hidden(place.key),
            _ => None,
        }
    }

    fn neural_hidden(&self, key: &str) -> Option<String> {
        let is_shown = if key == "AmdNrQuickPreset" {
            self.is_quick() || self.is_native()
        } else if self.is_native() {
            let known = ["AmdNrPlacement", "AmdNrWorkingScale", "AmdNrInterleave"].contains(&key);
            if !known {
                return Some(format!(
                    "Belongs to AMD-NR, not to {NATIVE}, which AmdNrQuickNr is set to."
                ));
            }
            if !self.is("AmdNrQuickPreset", "Custom") {
                return Some("Only counts with AmdNrQuickPreset set to Custom.".to_owned());
            }
            true
        } else {
            self.is_quick() || self.settings.on("AmdNrEnabled")
        };
        (!is_shown).then(|| {
            "Neural Rendering is off. AmdNrQuickNr turns it on, set that first.".to_owned()
        })
    }

    fn no_effect(&self, key: &str) -> Option<String> {
        match key {
            "ShaderOptimizer" if self.engine.old => Some(text!("probe.newest").english()),
            "ShaderOptimizer" if self.has_switch("JAXE_PROBE_OPT") => {
                Some(text!("probe.override").english())
            }
            "D_global_illumination_quality" if self.locks_illumination() => Some(
                "With D_reflection_quality set to ultra the engine always uses high here."
                    .to_owned(),
            ),
            "LensEffects" => self.lens_issue().map(|issue| issue.english()),
            "UpscaleQuality" if self.is("Upscaler", "Off") || self.is("Upscaler", "Game") => {
                Some("Only counts with Upscaler set to one of jaxe's own upscalers.".to_owned())
            }
            // This one can still be picked: only Off is not possible with the quick setup.
            "AmdNrRuntime" => None,
            "AmdNrEnabled" => self
                .quick(key)
                .map(|_| "AmdNrQuickNr has turned it on.".to_owned()),
            _ => self.quick(key).map(|_| {
                "AmdNrQuickPreset sets this. Set that to Custom first to choose it by hand."
                    .to_owned()
            }),
        }
    }

    fn has_switch(&self, name: &str) -> bool {
        let entries = self.settings.get("Extra").split(';');
        entries.map(str::trim_start).any(|entry| {
            let value = entry
                .get(..name.len())
                .filter(|start| start.eq_ignore_ascii_case(name));
            value.is_some() && entry[name.len()..].starts_with('=')
        })
    }

    /// What the row can be set to now. A memory budget set by hand joins its list, before the last one.
    pub fn choices<'a>(&self, place: &Place<'a>) -> Vec<Cow<'a, str>> {
        let mut all = listed(place, self.settings.get(place.key));
        let gone = match place.key {
            "AmdNrQuickNr" if !self.offers_native() => NATIVE,
            "AmdNrRuntime" if self.is_quick() => "Off",
            "AmdNrInterleave" if self.is_native() => "Adaptive",
            _ => return all,
        };
        all.retain(|choice| choice != gone);
        all
    }

    fn offers_native(&self) -> bool {
        let fits = matches!(self.hardware.generation, Gen::Rdna3 | Gen::Rdna4);
        self.is_native() || (self.hardware.is_amd && fits)
    }

    /// The choice the row shows. It can be another one than the saved one, which stays for later.
    pub fn shown(&self, place: &Place) -> String {
        let key = place.key;
        let instead = match key {
            "D_global_illumination_quality" if self.locks_illumination() => Some("high"),
            // Adaptive belongs to AMD-NR. For the runtime in the engine it does what Off does.
            "AmdNrInterleave" if self.is_native() && self.is(key, "Adaptive") => Some("Off"),
            _ => self.quick(key),
        };
        let saved = self.settings.get(key);
        self.choice_for(place, instead.unwrap_or(saved))
    }

    /// The choice that stands for the saved value.
    pub fn saved(&self, place: &Place) -> String {
        self.choice_for(place, self.settings.get(place.key))
    }

    /// The choice a row shows for a value. An unknown value shows as the first choice.
    fn choice_for(&self, place: &Place, value: &str) -> String {
        let ultrawide = self.settings.get("Ultrawide");
        let value = match place.key {
            _ if place.kind == "text" => return value.trim().to_owned(),
            "Language" => label_of(value).unwrap_or(value),
            "Resolution" if is_ultrawide(ultrawide) => ultrawide,
            _ => value,
        };
        let list = listed(place, value);
        match find(&list, value) {
            Some(choice) => choice.to_owned(),
            None => list.first().map(|c| c.to_string()).unwrap_or_default(),
        }
    }

    /// Whether the row counts as changed in the window. One that does nothing does not.
    pub fn is_changed(&self, place: &Place) -> bool {
        let counts = match place.key {
            "Theme" | "Language" => false,
            "LensEffects" => self.lens_issue().is_none(),
            key => self.quick(key).is_none(),
        };
        counts && self.hidden(place).is_none() && !same(&self.saved(place), place.base)
    }
}

pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn without_star(value: &str) -> &str {
    value.strip_prefix('★').map_or(value, str::trim_start)
}

/// All of a row's choices, with a memory budget that is set by hand.
fn listed<'a>(place: &Place<'a>, value: &str) -> Vec<Cow<'a, str>> {
    let mut all: Vec<Cow<str>> = place.choices.iter().map(|c| c.as_str().into()).collect();
    if place.key == "StreamBudget"
        && let Some(own) = megabytes(value)
        && !all.iter().any(|choice| *choice == own)
    {
        all.insert(all.len().saturating_sub(1), own.into());
    }
    all
}

/// `1650` or `1650 MB`, as the row lists it.
pub fn megabytes(value: &str) -> Option<String> {
    let end = value.len().checked_sub(2).and_then(|at| value.get(at..));
    let amount = match end {
        Some(end) if end.eq_ignore_ascii_case("MB") => value[..value.len() - 2].trim_end(),
        _ => value,
    };
    let is_number = !amount.is_empty() && amount.bytes().all(|b| b.is_ascii_digit());
    (is_number && amount.bytes().any(|b| b != b'0')).then(|| format!("{amount} MB"))
}

/// The choice that is meant: as it is written, in another case, or without the star of the best one.
pub fn find<'a>(list: &'a [Cow<str>], value: &str) -> Option<&'a str> {
    let plain = without_star(value);
    let own = megabytes(value);
    let any = |fits: &dyn Fn(&str) -> bool| list.iter().map(|c| &**c).find(|c| fits(c));
    any(&|choice| choice == value)
        .or_else(|| any(&|choice| same(choice, value)))
        .or_else(|| any(&|choice| same(without_star(choice), plain)))
        .or_else(|| any(&|choice| own.as_deref() == Some(choice)))
}

fn is_ultrawide(value: &str) -> bool {
    !same(value, "Off") && schema().ultrawide.iter().any(|size| same(size, value))
}

/// A language as the row shows it, by the name `jaxe.ini` has.
pub fn label_of(name: &str) -> Option<&'static str> {
    let mut all = schema().languages.iter();
    all.find(|language| same(&language.name, name))
        .map(|language| language.label.as_str())
}

/// What to save for a choice of this row alone: `changesFor`.
pub fn own_changes(place: &Place<'static>, choice: &str) -> Changes {
    match place.key {
        // An earlier size must not stay behind as a height limit nobody sees.
        "Resolution" if is_ultrawide(choice) => vec![
            ("Resolution", "Profile".to_owned()),
            ("Ultrawide", choice.to_owned()),
        ],
        "Resolution" => vec![
            ("Resolution", choice.to_owned()),
            ("Ultrawide", "Off".to_owned()),
        ],
        "Language" => {
            let mut all = schema().languages.iter();
            let language = all.find(|language| language.label == choice);
            vec![(
                "Language",
                language.map_or("English", |l| &l.name).to_owned(),
            )]
        }
        key => vec![(key, choice.to_owned())],
    }
}

/// What to save when the player picks a choice, with the settings that go with it: `picked`.
pub fn picked(place: &Place<'static>, choice: &str) -> Changes {
    let mut changes = own_changes(place, choice);
    match place.key {
        "FrameGen" => changes.push(("AmdNrFgMode", mode_for(choice))),
        "AmdNrFgMode" => changes.push(("FrameGen", frames_for(choice))),
        // A runtime picked by hand would go on without the quick setup.
        "AmdNrQuickNr" if same(choice, "Off") => changes.push(("AmdNrRuntime", "Off".to_owned())),
        "AmdNrOtterRR" if same(choice, "On") => changes.push(("AmdNrEnabled", "On".to_owned())),
        _ => {}
    }
    changes
}

/// The first half of `Get-LinkedFrameGen`.
fn mode_for(frames: &str) -> String {
    let own = (3..=6).find(|count| same(frames, &xess(*count)));
    own.map_or_else(|| "Off".to_owned(), |count| format!("XeFG {count}x"))
}

/// The second half.
fn frames_for(mode: &str) -> String {
    if same(mode, "FSR-FG 2x") {
        return "FSR 2x".to_owned();
    }
    let count = (2..=6).find(|count| same(mode, &format!("XeFG {count}x")));
    count.map_or_else(|| "Off".to_owned(), xess)
}

fn xess(count: u8) -> String {
    match count {
        2 => "XeSS 2x".to_owned(),
        3 | 4 => format!("XeSS {count}x (OptiScaler)"),
        _ => format!("XeSS {count}x (AMD-NR)"),
    }
}

/// A choice as the window names it: `choiceText`.
pub fn choice_name(place: &Place, choice: &str) -> String {
    match (place.key, choice) {
        ("AmdNrQuickNr", "On") => "AMD-NR".to_owned(),
        ("AmdNrQuickNr", NATIVE) => text!("nr.native").english(),
        (key, _) if place.kind == "slider" && choice != "Default" => slider_name(key, choice),
        _ => choice.to_owned(),
    }
}

/// `Get-SliderText`: the values are the engine's own numbers.
fn slider_name(key: &str, choice: &str) -> String {
    match (key, choice) {
        ("CameraFov", _) => return format!("{choice}×"),
        ("D_lens_flare_intensity", "Profile") => return "100%".to_owned(),
        (_, "Profile") => return named("opt.Profile".to_owned(), choice),
        (_, "off") => return text!("ui.sliderOff").english(),
        _ => {}
    }
    match choice.parse::<f64>() {
        Ok(number) if key == "D_exposure" => {
            let sign = if number > 0.0 { "+" } else { "" };
            format!("{sign}{number:.2} EV")
        }
        Ok(number) => format!("{}%", (number * 100.0).round()),
        Err(_) => choice.to_owned(),
    }
}

/// The English text of a key that is put together, or `other` without one.
pub fn named(key: String, other: &str) -> String {
    let text = Text { key, args: vec![] };
    if text.exists() {
        text.english()
    } else {
        other.to_owned()
    }
}
