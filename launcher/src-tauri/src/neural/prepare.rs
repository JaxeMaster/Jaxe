//! The part of `Start-Game` that belongs here: what the plan needs is brought in or the plan does without it.

use crate::hardware::{Gen, Hardware};
use crate::launch::{Plan, Run};
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::text;
use crate::ui::{Done, Kind, Ui};

use super::Kit;
use super::amdnr::{self, is_off};
use super::fetch::Transfers;
use super::opti::{self, Placed};
use super::packages::Id;
use super::quick::GONE;

const XESS_FG: &str = "JAXE_XESS_FG";
const UNCAPPED: &str = "JAXE_XESS_FG_UNCAPPED";

/// `engine`: the file name of the one that starts.
pub struct Start<'a> {
    pub kit: &'a Kit,
    pub ui: &'a dyn Ui,
    pub transfers: &'a dyn Transfers,
    pub hardware: &'a Hardware,
    pub settings: &'a Settings,
    pub engine: &'a str,
    pub run: Run,
}

fn is_xefg(amdnr: &Pairs) -> bool {
    let mode = amdnr.text("FgMode").get(..4).unwrap_or("");
    mode.eq_ignore_ascii_case("XeFG")
}

fn has_mode(plan: &Plan, mode: &str) -> bool {
    let opti = plan.opti.as_ref();
    opti.is_some_and(|o| o.mode.eq_ignore_ascii_case(mode))
}

fn no_xess_fg(plan: &mut Plan) {
    plan.env.remove(XESS_FG);
    plan.env.remove(UNCAPPED);
}

/// The player's own OptiScaler makes the frames: none of the launcher's beside it.
fn no_frame_generation(plan: &mut Plan) {
    no_xess_fg(plan);
    plan.env.remove("JAXE_FRAME_GENERATION");
    plan.env.remove("JAXE_FRAME_GENERATOR");
    plan.game.set("frame_generation", "off");
}

impl Start<'_> {
    pub fn prepare(&self, plan: &mut Plan) -> Done {
        let Self { kit, ui, .. } = *self;
        let needs_xess = plan.env.text("JAXE_UPSCALER").eq_ignore_ascii_case("xess")
            || !plan.env.text(XESS_FG).is_empty()
            || has_mode(plan, "xefg")
            || plan.amdnr.as_ref().is_some_and(is_xefg);
        let needs_anr = has_mode(plan, "anr");
        let is_play = !self.run.is_bench() && self.run != Run::Tune;
        if is_play && !ui.is_console() && self.settings.is("AmdNrQuickNr", GONE) {
            ui.toast("E946", text!("neural.nativeGone"));
        }
        if is_play && (needs_xess || needs_anr || plan.amdnr.is_some()) {
            let amdnr = plan.amdnr.as_ref();
            kit.update_for_play(ui, self.transfers, needs_xess, needs_anr, amdnr)?;
        }
        if needs_xess && !kit.has_xess() && !kit.request(ui, self.transfers, Id::Xess)? {
            self.without_xess(plan);
        }
        self.suite(plan)?;
        if needs_anr && !kit.has_anr() && !kit.request(ui, self.transfers, Id::Anr)? {
            ui.say(Kind::Info, vec![text!("neural.noAnr")]);
            plan.opti = None;
            self.use_fsr(plan);
        }
        ui.check()?;

        let provider = plan
            .opti
            .as_ref()
            .and_then(|op| super::provider::module(&op.mode).map(|path| (op.mode.clone(), path)));
        if provider.is_none() {
            opti::repair_own(kit, self.settings)?;
        }

        let wanted = plan.amdnr.as_ref().map(|nr| nr.text("Runtime").to_owned());
        let placed = match plan.amdnr.as_mut() {
            Some(nr) => amdnr::set(kit, ui, nr, &mut plan.env, self.engine)?,
            None => opti::set(kit, ui, plan.opti.as_ref())?,
        };
        ui.check()?;
        let is_skipped = |nr: &Pairs| nr.text("Runtime").eq_ignore_ascii_case("Off");
        if wanted.is_some_and(|r| !is_off(&r)) && plan.amdnr.as_ref().is_some_and(is_skipped) {
            plan.summary += ", neural rendering skipped (setup incomplete)";
        }
        if let Some((mode, path)) = provider {
            if placed == Placed::Ours {
                plan.env.set("JAXE_UPSCALER_VARIANT", &mode);
                plan.env
                    .set("JAXE_UPSCALER_MODULE", kit.bin.join(path).display());
            } else {
                if placed == (Placed::Own { makes_frames: true }) {
                    no_frame_generation(plan);
                }
                plan.opti = None;
                plan.summary += ", custom upscaler unavailable";
                if !ui.is_console() {
                    let reason = match mode.as_str() {
                        "noexcuse" => text!("msg.noExcuseUnavailable"),
                        "dittosr" => text!("msg.dittoUnavailable"),
                        _ => text!("msg.liteUnavailable"),
                    };
                    ui.toast("E946", reason);
                }
            }
            return Ok(());
        }
        if placed != Placed::Ours {
            self.without_opti(plan, placed);
        }
        Ok(())
    }

    /// FSR's frame generation at 2x in place of a pick that is not there.
    fn use_fsr(&self, plan: &mut Plan) {
        plan.env.set("JAXE_FRAME_GENERATION", "2x");
        plan.env.set("JAXE_FRAME_GENERATOR", "fsr");
        plan.game.set("frame_generation", "2x");
        plan.game.set("frame_generator", "fsr");
        if self.hardware.generation != Gen::Rdna4 {
            plan.env.set("JAXE_FSR_FG_VERSION", "3.1");
        }
    }

    fn without_xess(&self, plan: &mut Plan) {
        self.ui.say(Kind::Info, vec![text!("neural.noXess")]);
        if plan.env.text("JAXE_UPSCALER").eq_ignore_ascii_case("xess") {
            plan.env.set("JAXE_UPSCALER", "fsr");
            if let Some(opti) = &mut plan.opti {
                opti.upscaler = "fsr".to_owned();
            }
            if let Some(amdnr) = &mut plan.amdnr {
                amdnr.set("Upscaler", "fsr");
            }
        }
        let has_xefg = plan.amdnr.as_ref().is_some_and(is_xefg);
        if plan.env.text(XESS_FG).is_empty() && !has_mode(plan, "xefg") && !has_xefg {
            return;
        }
        no_xess_fg(plan);
        if has_mode(plan, "xefg") {
            plan.opti = None;
        }
        if let Some(amdnr) = plan.amdnr.as_mut().filter(|_| has_xefg) {
            amdnr.set("FgMode", "Off");
            amdnr.set("Count", 0);
        }
        self.use_fsr(plan);
    }

    /// Asks before the first download of the suite.
    fn suite(&self, plan: &mut Plan) -> Done {
        let Self { kit, ui, .. } = *self;
        if plan.amdnr.is_none() {
            return Ok(());
        }
        if !kit.has_suite() {
            let version = kit.pins.suite.version;
            if !ui.confirm(vec![text!("neural.askSuite", version)]) {
                plan.amdnr = None;
            } else if !kit.request(ui, self.transfers, Id::Suite)? {
                ui.say(Kind::Warning, vec![text!("neural.noSuite")]);
                plan.amdnr = None;
            }
        }
        ui.check()?;
        // Only the suite makes more than four.
        let count = plan.env.text(XESS_FG).trim().parse::<i32>();
        if plan.amdnr.is_none() && count.is_ok_and(|n| n > 4) {
            no_xess_fg(plan);
        }
        Ok(())
    }

    /// OptiScaler is not there, or it is the player's own.
    fn without_opti(&self, plan: &mut Plan, placed: Placed) {
        let makes_frames = placed == Placed::Own { makes_frames: true };
        let is_own = matches!(placed, Placed::Own { .. });
        if let Some(amdnr) = plan.amdnr.take() {
            if makes_frames {
                no_frame_generation(plan);
            } else if is_xefg(&amdnr) {
                plan.env.set(XESS_FG, 2);
                plan.env.remove(UNCAPPED);
            }
            return;
        }
        let Some(opti) = &plan.opti else { return };
        let is_xefg = opti.mode.eq_ignore_ascii_case("xefg");
        if makes_frames {
            no_frame_generation(plan);
        } else if is_xefg {
            if !is_own {
                self.ui.say(Kind::Info, vec![text!("neural.noOptiXess")]);
            }
            plan.env.set(XESS_FG, 2);
        } else {
            if !is_own {
                self.ui.say(Kind::Info, vec![text!("neural.noOptiFsr")]);
            }
            self.use_fsr(plan);
        }
    }
}
