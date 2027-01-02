//! Which settings Tune tries, in which order: `$TuneSteps` and the choices in `Invoke-Tune`.

use crate::hardware::Gen;
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::text;
use crate::text::Text;

const FSR31: &str = "3.1 (FSR 3)";

/// Tune measures at one size, with the upscaler and the anti-aliasing it was made for.
const COMMON: [(&str, &str); 3] = [
    ("Resolution", "1080p"),
    ("Upscaler", "FSR"),
    ("Taa", "Default"),
];

type Keys = Vec<(&'static str, String)>;

/// What `Get-ProfileDisplay` says that Tune uses.
pub struct Display<'a> {
    /// The render size the profile stands for, `None` when it follows the monitor.
    pub quality: Option<&'a str>,
    /// `MonitorAboveQuality`: following the monitor renders more than FSR Quality does.
    pub above_quality: bool,
}

struct Plan {
    name: Text,
    fsr31: bool,
    scale: Option<&'static str>,
    detail: &'static [(&'static str, &'static str)],
}

impl Plan {
    fn detail(name: Text, detail: &'static [(&'static str, &'static str)]) -> Self {
        Self {
            name,
            fsr31: false,
            scale: None,
            detail,
        }
    }
}

/// A step as it runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: Text,
    /// The settings it differs in from the others.
    keys: Keys,
}

impl Step {
    fn fsr31(&self) -> bool {
        self.keys.iter().any(|(key, _)| *key == "FsrVersion")
    }
}

/// The steps that are left, given what the earlier ones reached.
pub struct Steps {
    settings: Settings,
    trial: bool,
    scale: String,
    left: std::vec::IntoIter<Plan>,
    seen: Vec<String>,
    /// How many `next` gave out.
    given: usize,
    pub best: Option<(Step, f64)>,
}

impl Steps {
    pub fn new(settings: &Settings, generation: Gen, display: &Display) -> Self {
        // Either FSR version can be the faster one on RX 7000, so on Auto both are measured.
        let trial = generation == Gen::Rdna3
            && settings.is("FsrVersion", "Auto")
            && !settings.is("Engine", "RX 6000 build");
        let mut scale = settings.get("UpscaleQuality").to_owned();
        if scale.is_empty() || scale.eq_ignore_ascii_case("Profile") {
            scale = display.quality.unwrap_or("Profile").to_owned();
        }
        let is = |value: &str| scale.eq_ignore_ascii_case(value);
        let above = is("Native") || is("Ultra Quality") || is("Profile") && display.above_quality;

        let mut plans = vec![Plan::detail(text!("tune.step.profile"), &[])];
        if trial {
            plans.push(Plan {
                fsr31: true,
                ..Plan::detail(text!("tune.step.fsr31"), &[])
            });
        }
        // Render scale at the profile's detail comes before less detail in the world.
        if above {
            plans.push(Plan {
                scale: Some("Quality"),
                ..Plan::detail(text!("tune.step.profile"), &[])
            });
        }
        plans.extend([
            Plan::detail(
                text!("tune.step.less"),
                &[("D_lod_scale", "0.75"), ("D_grass_lod", "0.5")],
            ),
            Plan::detail(
                text!("tune.step.lesser"),
                &[
                    ("D_lod_scale", "0.75"),
                    ("D_grass_lod", "0.25"),
                    ("D_small_cull_threshold", "2"),
                ],
            ),
            Plan::detail(
                text!("tune.step.least"),
                &[
                    ("D_lod_scale", "0.5"),
                    ("D_grass_lod", "0.25"),
                    ("D_small_cull_threshold", "4"),
                ],
            ),
        ]);
        Self {
            settings: settings.clone(),
            trial,
            scale,
            left: plans.into_iter(),
            seen: vec![],
            given: 0,
            best: None,
        }
    }

    /// The next step and the settings to run it with. `game` says what the game gets for them.
    pub fn next(&mut self, game: impl Fn(&Settings) -> Pairs) -> Option<(Step, Settings)> {
        loop {
            let plan = self.left.next()?;
            if let Some(scale) = plan.scale {
                scale.clone_into(&mut self.scale);
            }
            // The faster version stays for the steps with less detail. On a tie that is Auto.
            let winner = self.trial
                && !plan.fsr31
                && self.best.as_ref().is_some_and(|(step, _)| step.fsr31());
            let name = if winner {
                text!("tune.step.scaleFsr31", plan.name, &self.scale)
            } else {
                text!("tune.step.scale", plan.name, &self.scale)
            };
            let mut keys = Keys::new();
            if plan.fsr31 || winner {
                keys.push(("FsrVersion", FSR31.to_owned()));
            }
            keys.push(("UpscaleQuality", self.scale.clone()));
            keys.extend(plan.detail.iter().map(|(k, v)| (*k, (*v).to_owned())));
            let step = Step { name, keys };

            let mut run = self.settings.clone();
            for (key, value) in with_step(&self.settings, &step) {
                run.set(key, &value);
            }
            for (key, value) in [
                ("FrameRate", "Uncapped"),
                ("FrameGen", "Off"),
                ("AmdNrFgMode", "Off"),
            ] {
                run.set(key, value);
            }
            // Compare what the game receives: on Low end the first reduction is what the profile has already, and the
            // slider for the draw distance can make further steps the same.
            let game = game(&run);
            let received = [
                "fsr_version",
                "upscaler_mode",
                "lod_scale",
                "grass_lod",
                "small_cull_threshold",
            ]
            .map(|key| game.text(key).to_lowercase())
            .join("|");
            if !self.seen.contains(&received) {
                self.seen.push(received);
                self.given += 1;
                return Some((step, run));
            }
        }
    }

    /// The number of the step `next` gave last, from 1, and how many there are at most: one that is fast enough is the
    /// last, and one the game gets the same for as for an earlier one is left out.
    pub fn count(&self) -> (usize, usize) {
        (self.given, self.given + self.left.len())
    }

    pub fn scored(&mut self, step: Step, fps: f64) {
        if self.best.as_ref().is_none_or(|(_, best)| fps > *best) {
            self.best = Some((step, fps));
        }
    }
}

/// The settings to save once a step won. Frame generation, ultrawide and the rest stay the player's.
pub fn kept(settings: &Settings, step: &Step, target: u32) -> Keys {
    let mut keys = with_step(settings, step);
    keys.push(("FrameRate", target.to_string()));
    keys
}

fn with_step(settings: &Settings, step: &Step) -> Keys {
    let details = settings
        .iter()
        .map(|(key, _)| key)
        .filter(|key| key.starts_with("D_"))
        .filter(|key| !step.keys.iter().any(|(k, _)| k == key));
    let mut keys: Keys = details.map(|key| (key, "Profile".to_owned())).collect();
    keys.extend(COMMON.map(|(key, value)| (key, value.to_owned())));
    keys.extend(step.keys.iter().cloned());
    keys
}
