//! What a plan says about itself, in English, and the native neural renderer it decides on along the way.

use crate::hardware::Gen;
use crate::pairs::Pairs;

use super::Menus;
use super::plan::{Draft, Lighting, starts_with};
use super::policy::is_one_of;
use super::profile::series_profile;

impl Draft<'_> {
    pub fn summary(&mut self, lighting: &Lighting, cpu: &str, menus: Option<Menus>) -> String {
        let mut sum = self.headline();
        if self.old && self.s.is("Console", "PS5 Pro") {
            sum += ", PS5 Pro requires the newest engine";
        }
        if self.is("JAXE_RADEON_LIGHTING", "1") {
            sum += ", Radeon lighting";
            if !lighting.conflicts.is_empty() {
                sum += &format!(" (ignored {})", lighting.conflicts.join(", "));
            }
        } else if lighting.wanted {
            sum += ", Radeon lighting unavailable";
        }
        sum += match self.taa.to_ascii_lowercase().as_str() {
            "on (taa 1)" => ", TAA 1",
            "on (taa 2)" => ", TAA 2",
            "off" if !self.generates("Off") => ", TAA kept on (frame gen)",
            _ => "",
        };
        if !self.generates("Off") {
            sum += &format!(" + {} frame gen", self.frame_gen);
        }
        sum += &self.native_neural();
        if let Some(suite) = &self.amdnr {
            sum += &neural(suite);
        }
        if cpu != "standard" {
            sum += &format!(", CPU balancing {cpu}");
        }
        if self.s.is("Compile", "Smooth") {
            sum += ", smooth compiles";
        }
        if self.s.on("DebugMode") {
            sum += ", DEBUG MODE (slower)";
        }
        sum += &self.mod_menus(menus);
        if !self.e.text("JAXE_ANTILAG2").is_empty() {
            sum += ", Anti-Lag 2";
        } else if self.s.on("AntiLag") {
            sum += ", Anti-Lag 2 OFF (it works with frame gen Off or FSR 2x only)";
        }
        sum
    }

    fn headline(&self) -> String {
        let upscaler = if self.upscaler.eq_ignore_ascii_case("Game") {
            "game's FSR".to_owned()
        } else if !self.upscaler.eq_ignore_ascii_case("Off") {
            format!("{} {}", self.upscaler, self.quality)
        } else if self.game.text("taa") == "0" {
            "native (TAA off)".to_owned()
        } else {
            "native TAA".to_owned()
        };
        let size = if self.size.eq_ignore_ascii_case("Game") {
            "game's own size"
        } else {
            &self.size
        };
        format!(
            "{}{}  |  {}, {size}, {upscaler}, {} fps",
            series_profile(self.hw, &self.s),
            if self.low { " (lighter)" } else { "" },
            self.console,
            self.rate
        )
    }

    /// Native Mochi: one internal setting for placement, percent and the frames to rebuild. An upscaler of the game's,
    /// the older engine or a benchmark never needs its download.
    fn native_neural(&mut self) -> String {
        self.e.remove("JAXE_NATIVE_NR");
        let s = &self.s;
        if !s.is("AmdNrQuickNr", "Native Mochi") || self.run.is_bench() {
            return String::new();
        }
        let current = matches!(self.hw.generation, Gen::Rdna3 | Gen::Rdna4) && !self.old;
        if !self.hw.is_amd || !current {
            return ", Native Mochi unavailable (needs RX 7000/9000 and newest engine)".to_owned();
        }
        if !is_one_of(self.e.text("JAXE_UPSCALER"), &["fsr", "xess"]) {
            return ", Native Mochi needs FSR or XeSS".to_owned();
        }
        let preset = s.get("AmdNrQuickPreset");
        let how = match preset.to_ascii_lowercase().as_str() {
            "quality" => "post,100,0".to_owned(),
            "low latency" => "pre,75,0".to_owned(),
            "custom" => {
                let after = starts_with(s.get("AmdNrPlacement"), "After");
                let share = s.get("AmdNrWorkingScale").strip_suffix('%');
                let share = share.filter(|n| ["50", "67", "75", "85", "100"].contains(n));
                format!(
                    "{},{},{}",
                    if after { "post" } else { "pre" },
                    share.unwrap_or("100"),
                    i32::from(s.is("AmdNrInterleave", "On (Faster)"))
                )
            }
            _ => "pre,100,0".to_owned(),
        };
        self.e.set("JAXE_NATIVE_NR", how);
        format!(", Native Mochi ({preset})")
    }

    /// Multiplayer needs the rebuilt VISE core for either menu. Says why Insert and F12 do nothing.
    fn mod_menus(&self, menus: Option<Menus>) -> String {
        let s = &self.s;
        let core = self.install.root.join("vise-patched").join("vise_core.dll");
        let missing = s.on("Multiplayer") && !core.exists();
        let off = |installed: Option<bool>| match installed {
            _ if missing => " OFF (multiplayer compatibility file is missing)",
            Some(false) => " OFF (setup failed)",
            _ => "",
        };
        let mut sum = String::new();
        if s.on("ModMenu") {
            sum += ", mod menu";
            sum += off(menus.map(|m| m.vise));
        }
        if s.on("Kerosene") {
            sum += ", Kerosene";
            sum += if s.is("Mods", "Off") {
                " OFF (Mods is off)"
            } else {
                off(menus.map(|m| m.kerosene))
            };
        }
        sum
    }
}

fn neural(suite: &Pairs) -> String {
    let mut tags = Vec::new();
    for name in ["Runtime", "RayRegen"] {
        let value = suite.text(name);
        if !value.is_empty() && !value.eq_ignore_ascii_case("Off") {
            tags.push(without_note(value).to_owned());
        }
    }
    let fast = suite.text("Fsr4Fast");
    if !fast.is_empty() && !fast.eq_ignore_ascii_case("Off (Stock)") {
        tags.push(format!("FSR4 {fast}"));
    }
    if tags.is_empty() {
        ", AMD-NR".to_owned()
    } else {
        format!(", AMD-NR ({})", tags.join(", "))
    }
}

/// `\s*\(.*\)$` taken off.
fn without_note(value: &str) -> &str {
    match value.find('(') {
        Some(at) if value.ends_with(')') => value[..at].trim_end(),
        _ => value,
    }
}
