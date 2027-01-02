//! `jaxe.ini` as the PowerShell launcher reads and writes it: these tests run the real `Load-Settings` and
//! `Save-Settings` of `release/jaxe.ps1` (through `tools/settings.ps1`) and compare them with this launcher.
//!
//! They need PowerShell: `JAXE_PWSH`, `pwsh` or `powershell.exe`. Without one they fail rather than pass untested.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use jaxe_launcher::ini::Document;
use jaxe_launcher::schema::schema;
use jaxe_launcher::settings::Settings;
use jaxe_launcher::store::Store;
use jaxe_launcher::testing::powershell;

type Pairs = Vec<(String, String)>;

/// A folder with a `jaxe.ini`, removed afterwards.
struct Case(PathBuf);

impl Case {
    fn new(name: &str, ini: &[u8]) -> Self {
        let dir = std::env::temp_dir().join(format!("jaxe-parity-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("jaxe.ini"), ini).unwrap();
        Self(dir)
    }

    fn ini(&self) -> PathBuf {
        self.0.join("jaxe.ini")
    }

    fn bytes(&self) -> Vec<u8> {
        fs::read(self.ini()).unwrap()
    }

    /// Runs the PowerShell launcher's functions on the file and returns the settings it ends up with.
    fn powershell(&self, more: &[&str]) -> Pairs {
        let launcher = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let out = self.0.join("settings.json");
        let run = Command::new(powershell())
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(launcher.join("tools").join("settings.ps1"))
            .arg("-Release")
            .arg(launcher.parent().unwrap().join("release"))
            .arg("-Ini")
            .arg(self.ini())
            .arg("-Out")
            .arg(&out)
            .args(more)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let list: Pairs = serde_json::from_slice(&fs::read(out).unwrap()).unwrap();
        list.into_iter()
            .map(|(key, value)| (default_spelling(key), value))
            .collect()
    }

    fn here(&self) -> Pairs {
        let settings = Settings::read(&Document::decode(&self.bytes()));
        settings
            .iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    fn save(&self, key: &str, value: &str) {
        let changes = BTreeMap::from([(key.to_owned(), value.to_owned())]);
        Store::new(self.ini()).save(&changes, |_| true).unwrap();
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Both launchers find `THEME=` as `Theme`. PowerShell's table then carries on with the file's spelling; the names are
/// compared in the one of the defaults.
fn default_spelling(key: String) -> String {
    let known = schema()
        .defaults
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&key));
    known.map_or(key, |(name, _)| name.clone())
}

/// PowerShell 7 writes UTF-8 without a byte-order mark and the system's line ends where Windows PowerShell 5.1, which
/// the launcher runs in, writes the mark and CRLF. This gives its files the form of 5.1.
fn as_windows_powershell(bytes: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(bytes)
        .unwrap()
        .trim_start_matches('\u{feff}');
    let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
    [b"\xef\xbb\xbf", lines.as_bytes()].concat()
}

/// A file an earlier launcher left: keys missing, retired values and spellings, one key twice, and lines that a newer
/// version or the player put there.
const OLD: &str = "\u{feff}; my settings\r\n\
    Profile=Ultra\r\nConsole=Series X Ultra\r\nResolution=3440x1440 (21:9)\r\nprofilerules=updated\r\n\
    D_reflection_quality=★ Ultra\r\nD_volumetrics_quality=ultra\r\nD_global_illumination_quality=ULTRA\r\n\
    D_lens_flare_intensity=ultraviolet\r\nFlickerProtection=Sometimes\r\nLanguage=Español (Spanish)\r\n\
    Extra=JAXE_A=1;;JAXE_INPUT_SCRIPT=a:1;JAXE_B=x=y; \r\nShowUltraPill=On\r\nSmoothOnce=3\r\n\
    Theme=Gold\r\nTHEME=Midnight\r\nGameDir=D:\\Games\\Título\r\nTesterKey=jxt_not_a_real_key\r\n\
    FutureSetting=keep me\r\nA line of text\r\n =nothing\r\nStreamBudget=1650\r\n";

#[test]
fn the_defaults_are_those_of_jaxe_ps1() {
    // An empty file has every default, after the same clean-up.
    let case = Case::new("defaults", b"");
    assert_eq!(case.here(), case.powershell(&[]));
    let names: Vec<&str> = schema().defaults.iter().map(|(k, _)| k.as_str()).collect();
    assert!(names.len() > 100 && names.contains(&"DiscordPresence"));
}

#[test]
fn an_old_file_is_read_alike() {
    let case = Case::new("old", OLD.as_bytes());
    let here = case.here();
    assert_eq!(here, case.powershell(&[]));
    // And the file does exercise the old spellings.
    let get = |key: &str| here.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    assert_eq!(get("Ultrawide"), Some("3440x1440 (21:9)"));
    assert_eq!(get("ProfileRules"), Some("updated"));
    assert_eq!(get("D_reflection_quality"), Some("ultra"));
    assert_eq!(get("D_volumetrics_quality"), Some("high"));
    assert_eq!(get("Language"), Some("Español"));
    assert_eq!(get("Extra"), Some("JAXE_A=1;JAXE_B=x=y; "));
    assert_eq!(get("Theme"), Some("Midnight"));
}

#[test]
fn every_value_of_every_page_is_read_alike() {
    // Files with the n-th choice of every row, until each choice was in one.
    let text = include_str!("../../schema/settings.json");
    let json: serde_json::Value = serde_json::from_str(text).unwrap();
    let mut rows = Vec::new();
    for page in json["pages"].as_array().unwrap() {
        for section in page["sections"].as_array().unwrap() {
            rows.extend(section["rows"].as_array().unwrap());
        }
    }
    let longest = rows
        .iter()
        .map(|r| r["choices"].as_array().unwrap().len())
        .max()
        .unwrap();
    for n in (0..longest).filter(|n| *n < 12 || n % 12 == 0) {
        let mut ini = String::new();
        for row in &rows {
            let choices = row["choices"].as_array().unwrap();
            if let Some(choice) = choices.get(n % choices.len().max(1)) {
                ini += &format!(
                    "{}={}\n",
                    row["key"].as_str().unwrap(),
                    choice.as_str().unwrap()
                );
            }
        }
        let case = Case::new(&format!("choice-{n}"), format!("\u{feff}{ini}").as_bytes());
        assert_eq!(case.here(), case.powershell(&[]), "choice {n}");
    }
}

/// The first version's own settings, and every choice or default that a later one took away, up to 2026.12.24.
const FIRST: &str = "GameDir=\nProfile=Auto\nConsole=Profile\nFrameRate=50\nResolution=Profile\nCoop=On\nShowUltraPill=On\n\
    AutoHideHelp=Yes\nD_texture_detail=full\nD_texture_streaming_quality=ultra\nD_lod_scale=1.5\nD_grass_lod=1.5\n\
    D_small_cull_threshold=0\nD_directional_shadow_quality=ultra\nD_global_illumination_quality=high\n\
    D_volumetrics_quality=ultra\nD_particle_quality=ultra\nD_hair_gpu_memory_budget=ultra\nD_rt_directional_shadows=ultra\n\
    D_rt_dynamic_shadows=on\nAmdNrRayRegen=Auto\nAmdNrRrPreRdna4=On\nAmdNrRrPathTraced=On\nAmdNrRrSkinSmooth=On\n\
    AmdNrRrStability=Stable\nAmdNrOtterRR=On\n";

#[test]
fn choices_that_are_gone_are_read_alike() {
    let more = "Profile=off\nConsole= Ultra PC\nD_global_illumination_quality=ultra\nAmdNrRrStability=Responsive\n";
    for (name, ini) in [("first", FIRST), ("first-more", more)] {
        let case = Case::new(name, format!("\u{feff}{ini}").as_bytes());
        assert_eq!(case.here(), case.powershell(&[]), "{name}");
    }
}

#[test]
fn a_save_writes_the_bytes_save_settings_writes() {
    // The same change to a file the PowerShell launcher saved, made by each launcher.
    let theirs = Case::new("bytes-theirs", OLD.as_bytes());
    theirs.powershell(&["-Save"]);
    let saved = as_windows_powershell(&theirs.bytes());
    let ours = Case::new("bytes-ours", &saved);

    fs::write(theirs.ini(), &saved).unwrap();
    theirs.powershell(&["-Set", "UiScale=125%", "-Save"]);
    ours.save("UiScale", "125%");
    let written = ours.bytes();
    assert_eq!(written, as_windows_powershell(&theirs.bytes()));
    assert!(written.starts_with(b"\xef\xbb\xbf") && written.ends_with(b"DiscordPresence=On\r\n"));
    assert!(
        String::from_utf8(written)
            .unwrap()
            .contains("\r\nUiScale=125%\r\n")
    );
}

#[test]
fn a_round_trip_through_both_launchers_loses_nothing_here() {
    let case = Case::new("round-trip", OLD.as_bytes());
    let mut want = case.powershell(&[]);
    case.save("Theme", "Slate");
    want.iter_mut().find(|(k, _)| k == "Theme").unwrap().1 = "Slate".into();
    // The PowerShell launcher reads our file as its own old settings with the one change.
    assert_eq!(case.powershell(&[]), want);
    // Every other line is where and what it was, those it does not know included.
    let before: Vec<&str> = OLD.trim_start_matches('\u{feff}').split("\r\n").collect();
    let text = String::from_utf8(case.bytes()).unwrap();
    let after: Vec<&str> = text.trim_start_matches('\u{feff}').split("\r\n").collect();
    let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
    assert_eq!(before.len(), after.len());
    assert_eq!(changed, [(&"THEME=Midnight", &"THEME=Slate")]);

    // Changes that replace an old spelling reach the PowerShell launcher too.
    case.save("Ultrawide", "2560x1080 (21:9)");
    let theirs = case.powershell(&["-Save"]);
    assert!(theirs.contains(&("Ultrawide".into(), "2560x1080 (21:9)".into())));
    assert!(theirs.contains(&("Resolution".into(), "Profile".into())));
    // And its own save, which drops what it does not know, still reads the same here.
    assert_eq!(case.here(), theirs);
    assert!(
        !String::from_utf8(case.bytes())
            .unwrap()
            .contains("FutureSetting")
    );
}
