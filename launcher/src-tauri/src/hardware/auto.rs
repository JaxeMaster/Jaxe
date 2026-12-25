//! Settings picked for this PC: at the first start, and with *Detect best settings*.

use std::sync::{Arc, OnceLock};

use regex::Regex;

use super::{Gen, Hardware};
use crate::ctx::Ctx;
use crate::ini::Document;
use crate::launch;
use crate::schema::schema;
use crate::settings::Settings;
use crate::store::SaveError;
use crate::text;
use crate::text::Text;
use crate::title;
use crate::ui::{Done, Kind, Stop, Ui};

/// What `Reset-AutoSettings` puts back, besides the game's own graphics settings.
const AUTOMATIC: [&str; 18] = [
    "ProfileRules",
    "Profile",
    "Console",
    "Resolution",
    "Upscaler",
    "UpscaleQuality",
    "Taa",
    "FsrVersion",
    "FrameRate",
    "FrameGen",
    "AmdNrFgMode",
    "AntiLag",
    "Compile",
    "ShaderOptimizer",
    "CrashFix",
    "CrashData",
    "Window",
    "StreamBudget",
];

/// `Reset-AutoSettings`.
pub fn reset(settings: &mut Settings) {
    for (key, value) in &schema().defaults {
        if AUTOMATIC.contains(&key.as_str()) {
            settings.set(key, value);
        } else if key.starts_with("D_") {
            settings.set(key, "Profile");
        }
    }
}

/// The settings of a launcher that never ran here: `Load-Settings` without a file, then `Reset-AutoSettings`.
fn first(ctx: &Ctx) -> Settings {
    let mut settings = Settings::read(&Document::default());
    if let Some((dir, _)) = title::current(&ctx.install, &settings) {
        settings.set("GameDir", &dir.to_string_lossy());
    }
    reset(&mut settings);
    settings
}

/// Makes `jaxe.ini` when there is none. `jaxe.ps1` waits with it when it cannot tell the GPU or the memory, and its
/// next save writes the same values. Here it is made at once, as no setting can be saved without the file.
pub fn first_start(ctx: &Ctx) {
    if ctx.store.exists() {
        return;
    }
    // Without a file the window says that it is missing.
    if let Ok(snapshot) = ctx.store.create(&first(ctx)) {
        ctx.show_settings(&snapshot);
    }
}

/// The advanced switches that stand in for the automatic RX 6000 fixes.
fn guards() -> &'static Regex {
    static GUARDS: OnceLock<Regex> = OnceLock::new();
    GUARDS.get_or_init(|| {
        let names = "RX6000_GLASS_OPT|RX6000_QUAD_EDGES|RX6000_LIVE_LANES|HEAP_FIRST_LANE|KILLS_GO_ON|NO_LIVE_QUADS";
        Regex::new(&format!(r"(?i)^\s*JAXE_({names})\s*=")).expect("a valid pattern")
    })
}

/// What *Detect best settings* saves.
fn detected(settings: &Settings, rx6000: bool) -> Settings {
    let mut new = settings.clone();
    reset(&mut new);
    new.set("ProfileRules", "Updated");
    if rx6000 {
        new.set("Engine", "Auto");
        let kept: Vec<_> = settings
            .get("Extra")
            .split(';')
            .filter(|entry| !guards().is_match(entry))
            .collect();
        if kept.len() < settings.get("Extra").split(';').count() {
            new.set("Extra", &kept.join(";"));
        }
    }
    new
}

fn question(settings: &Settings, rx6000: bool) -> Vec<Text> {
    let mut lines = vec![text!("ui.confirmDetect")];
    if rx6000 {
        let auto = text!("opt.Auto");
        let (engine, fix) = (text!("lbl.Engine"), text!("lbl.CrashFix"));
        lines.push(text!("hardware.detectRx6000", engine, fix, auto.clone()));
        let names: Vec<_> = settings
            .get("Extra")
            .split(';')
            .filter(|entry| guards().is_match(entry))
            .map(|entry| entry.split('=').next().unwrap_or(entry))
            .collect();
        if !names.is_empty() {
            lines.push(text!("hardware.detectSwitches", &names.join(", "), auto));
        }
    }
    lines
}

/// The remark under the profiles, `$uiProfNoteText`. The plan's summary has "(lighter)" for the Low end profile.
fn remark(hardware: &Hardware, summary: &str) -> Option<Text> {
    if (1..8).contains(&hardware.vram_gb) && hardware.classic_vram_gb.is_none() {
        Some(text!("ui.smallCard"))
    } else if summary.contains(" (lighter)") {
        Some(text!("ui.profLowNote"))
    } else {
        None
    }
}

/// The button *Detect best settings*.
pub fn detect(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done<Option<Text>> {
    // Not with the "unknown" everything else goes on with when Windows takes long: this is saved.
    ctx.machine.read();
    // Detect selects Updated even when the current Classic profile names another GPU.
    let hardware = ctx.machine.get();
    let rx6000 = hardware.is_amd && hardware.generation == Gen::Rdna2;
    if !ui.confirm(question(&ctx.settings(), rx6000)) {
        return Err(Stop::Cancelled);
    }
    let old = ctx.settings();
    let new = detected(&old, rx6000);
    let changes: Vec<_> = new
        .iter()
        .filter(|(key, value)| old.get(key) != *value)
        .collect();
    ctx.change(&changes).map_err(|error| match error {
        SaveError::Busy => text!("app.saveBusy"),
        _ => text!("app.saveFailed"),
    })?;
    let summary = launch::preview(ctx).summary;
    let mut lines = vec![];
    if !summary.is_empty() {
        lines.push(text!("hardware.line", &summary));
    }
    lines.extend(remark(&ctx.machine.for_rules(&new), &summary));
    if !lines.is_empty() {
        ui.say(Kind::Info, lines);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::testing;
    use crate::ui::Script;

    fn rx6000() -> Hardware {
        Hardware {
            gpu: "AMD Radeon RX 6700 XT".into(),
            generation: Gen::Rdna2,
            is_amd: true,
            vram_gb: 12,
            ram_gb: 32,
            ..Hardware::default()
        }
    }

    #[test]
    fn the_first_start_makes_a_complete_file_with_the_game_beside_it() {
        let test = testing::ctx("first-start");
        fs::remove_file(test.install.ini()).unwrap();
        let config = r#"<Game><TitleId>1A2B</TitleId><Executable Name="Game.exe" Id="G"/></Game>"#;
        test.file("MicrosoftGame.Config", config);
        first_start(&test.ctx);
        let settings = test.settings();
        assert_eq!(settings.get("GameDir"), test.dir().to_string_lossy());
        assert_eq!(settings.get("ProfileRules"), "Classic");
        let text = fs::read_to_string(test.install.ini()).unwrap();
        assert_eq!(text.lines().count(), schema().defaults.len());
        assert_eq!(
            test.events().last().unwrap().0,
            crate::ctx::SETTINGS_CHANGED
        );
    }

    #[test]
    fn a_later_start_changes_nothing() {
        let test = testing::ctx("later-start");
        let before = fs::read(test.install.ini()).unwrap();
        first_start(&test.ctx);
        assert_eq!(fs::read(test.install.ini()).unwrap(), before);
        assert!(test.events().is_empty());
    }

    #[test]
    fn detecting_keeps_what_is_not_automatic_and_frees_the_rx6000_fixes() {
        let test = testing::ctx("detect");
        test.machine.set(rx6000());
        let extra = "JAXE_LOG=1; jaxe_kills_go_on = 1;JAXE_NO_LIVE_QUADS=0";
        test.ctx
            .change(&[
                ("Theme", "Gold"),
                ("Resolution", "1080p"),
                ("Ultrawide", "3440x1440 (21:9)"),
                ("D_lod_scale", "0.5"),
                ("Engine", "Newest"),
                ("CrashFix", "Off"),
                ("Extra", extra),
            ])
            .unwrap();
        let ui = Script::answering(&[Some(0)]);
        assert_eq!(detect(&test.ctx, &ui), Ok(None));
        let asked = &ui.told()[0];
        assert!(asked.contains("Engine / AMD crash fix → Auto"), "{asked}");
        assert!(asked.contains("KILLS_GO_ON") || asked.contains("kills_go_on"));
        let now = test.settings();
        let expected = [
            ("Theme", "Gold"),
            ("Ultrawide", "3440x1440 (21:9)"),
            ("Resolution", "Profile"),
            ("D_lod_scale", "Profile"),
            ("ProfileRules", "Updated"),
            ("Engine", "Auto"),
            ("CrashFix", "Auto"),
            ("Extra", "JAXE_LOG=1"),
        ];
        for (key, value) in expected {
            assert_eq!(now.get(key), value, "{key}");
        }
    }

    #[test]
    fn another_card_keeps_its_engine_and_switches() {
        let test = testing::ctx("detect-other");
        test.machine.set(Hardware {
            gpu: "NVIDIA GeForce RTX 4060".into(),
            vram_gb: 6,
            ..Hardware::default()
        });
        let own = [
            ("Engine", "RX 6000 build"),
            ("Extra", "JAXE_KILLS_GO_ON=1"),
            ("FrameRate", "60"),
        ];
        test.ctx.change(&own).unwrap();
        let ui = Script::answering(&[Some(0)]);
        detect(&test.ctx, &ui).unwrap();
        let now = test.settings();
        assert_eq!(now.get("Engine"), "RX 6000 build");
        assert_eq!(now.get("Extra"), "JAXE_KILLS_GO_ON=1");
        assert_eq!(now.get("FrameRate"), "Profile");
        assert!(!ui.told()[0].contains("RX 6000"));
        assert!(ui.told()[1].contains("Limited video memory"));
    }

    #[test]
    fn a_no_saves_nothing() {
        let test = testing::ctx("detect-no");
        test.machine.set(rx6000());
        let before = fs::read(test.install.ini()).unwrap();
        for answer in [Some(1), None] {
            let ui = Script::answering(&[answer]);
            assert_eq!(detect(&test.ctx, &ui), Err(Stop::Cancelled));
        }
        assert_eq!(fs::read(test.install.ini()).unwrap(), before);
    }
}
