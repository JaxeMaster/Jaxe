//! Exports and imports as the PowerShell launcher makes and reads them: `tools/transfer.ps1` runs the real functions of
//! `release/jaxe.ps1` on the same files. Needs PowerShell, as tests/parity.rs does.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use jaxe_launcher::ini::Document;
use jaxe_launcher::schema::schema;
use jaxe_launcher::settings::Settings;
use jaxe_launcher::testing::{self, Test};
use jaxe_launcher::transfer::{
    apply_settings, export_profile, import_profile, read_settings, write_settings,
};

const TITLE: &str = "1A2B3C4D";

fn settings(path: &Path) -> Settings {
    Settings::read(&Document::decode(&fs::read(path).unwrap()))
}

/// The settings before and the file to import, for what the two launchers could take differently.
fn cases() -> Vec<(String, String)> {
    let mut cases: Vec<(String, String)> = [
        ("", "Resolution=4K\nUpscaleQuality=Quality\nFrameRate=60\n"),
        (
            "ShaderOptimizer=Original\nProfileRules=Updated",
            "Resolution=4K\nUpscaleQuality=Quality\nFrameRate=60\nCompile=Smooth\n",
        ),
        ("ProfileRules=Updated", "resolution=4k\nTHEME=gold\n"),
        ("Ultrawide=3440x1440 (21:9)", "Resolution=1440p"),
        ("Resolution=4K", "Resolution=3440x1440 (21:9)"),
        ("", "D_texture_detail=full\nD_lod_scale=★ 1.5\nD_lod_scale=★1.5"),
        ("", "Theme=Gold\nTheme=Nope\nTheme= Red\nOverlay=On \n"),
        ("StreamBudget=1650 MB", "StreamBudget=1650 mb"),
        ("StreamBudget=1650", "Theme=Gold"),
        ("StreamBudget=2000 MB", "StreamBudget=1650 MB\n"),
        ("Language=Deutsch", "Language=Français\nLanguage=français (french)"),
        (
            "TesterKey=synthetic\nExtra=JAXE_A=1\nGameDir=C:\\Games\\Title",
            "TesterKey=x\nExtra=JAXE_BAD=1\nGameDir=C:\\Bad\nCacheDir=C:\\Bad\nProfile=RX 6000\n\
             CrashReports=Always\nCrashData=Next game\nUltrawide=3440x1440 (21:9)\nNope=1\n=1\n # x\n",
        ),
        ("CrashData=On", ""),
        // Gone, but what it kept off must stay off.
        ("AmdNrQuickNr=On", "amdnrquicknr=native mochi\nAmdNrEnabled=On"),
        ("AmdNrQuickNr=Native Mochi\nAmdNrEnabled=On", "Theme=Gold"),
        ("CrashData=Next game\nCrashReports=Never", "just text"),
    ]
    .into_iter()
    .map(|(now, file)| (now.to_owned(), file.to_owned()))
    .collect();
    // The last choice of every row: nothing that one launcher exports is lost in the other.
    let last: Vec<String> = schema()
        .defaults
        .iter()
        .filter_map(|(key, _)| Some(format!("{key}={}", schema().choices(key).last()?)))
        .collect();
    cases.push((last.join("\n"), last.join("\n")));
    cases
}

/// An install with everything a portable profile takes along.
fn install(name: &str) -> Test {
    let t = testing::ctx(name);
    let game = t.dir().join("game");
    t.file(
        "game/MicrosoftGame.Config",
        format!("<Executable Name=\"Game.exe\"/><TitleId>{TITLE}</TitleId>"),
    );
    t.file(
        "jaxe/jaxe.ini",
        format!(
            "\u{feff}Theme=Gold\r\nProfile=RX 6000\r\nResolution=1440p\r\nTesterKey=synthetic-key\r\nGameDir={}\r\n\
             Extra=JAXE_PRIVATE=1\r\nCrashData=On\r\nLanguage=Español\r\nD_texture_detail=★ full\r\n",
            game.display()
        ),
    );
    t.file(
        "jaxe/bin/bindings.ini",
        "Jump=Space\r\nName=Señal \"x\" \\ \u{7}\r\n",
    );
    t.file("jaxe/mods/order.ini", "First.dll=on");
    let data = format!("local/jaxe/data/{TITLE}");
    t.file(
        &format!("{data}/settings.ini"),
        "\u{feff}[Video]\r\nHud=1\r\n",
    );
    t.file(&format!("{data}/pad.ini"), "A=X");
    t.file(
        "jaxe/profiles.json",
        r#"{"Slot1":{"Profile":"RX 7000","Extra":"JAXE_PRIVATE=2","Saved":"2026-01-02","Name":"Noche\tseñal",
            "Settings":{"Resolution":"4K","TesterKey":"synthetic-key","CrashData":"On","Theme":"Nope",
            "D_texture_detail":"★ full","D_lod_scale":"1.5","Upscaler":"FSR"}},
            "Slot3":{"Profile":"Unknown","Settings":{}},"Slot4":{"Name":"empty"}}"#,
    );
    t
}

/// The files of an install, without the backups, whose folder has a name of its own each time.
fn files(t: &Test) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("profile-backups") {
                continue;
            } else if path.is_dir() {
                walk(root, &path, found);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                found.insert(name.replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    let mut found = BTreeMap::new();
    for part in ["jaxe", "local"] {
        walk(t.dir(), &t.dir().join(part), &mut found);
    }
    found
}

fn copy(from: &Path, to: &Path) {
    jaxe_launcher::files::copy_tree(from, to).unwrap();
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn text_of(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    text.trim_start_matches('\u{feff}').to_owned()
}

/// Changes a target install so that an import has something to do.
fn change(t: &Test) {
    t.ctx
        .change(&[
            ("Resolution", "720p"),
            ("Profile", "Auto"),
            ("Theme", "Red"),
        ])
        .unwrap();
    t.file(&format!("local/jaxe/data/{TITLE}/pad.ini"), "A=B");
    t.file(&format!("local/jaxe/data/{TITLE}/hud.ini"), "Own=1");
    fs::remove_file(t.dir().join("jaxe/mods/order.ini")).unwrap();
    fs::remove_file(t.dir().join("jaxe/profiles.json")).unwrap();
}

#[test]
fn a_file_of_either_launcher_is_read_by_the_other_with_the_same_result() {
    let work = testing::ctx("transfer-parity");
    let cases = cases();
    let case =
        |i: usize, end: &str| -> PathBuf { work.dir().join(format!("settings/{i:02}{end}")) };
    for (i, (now, file)) in cases.iter().enumerate() {
        work.file(&format!("settings/{i:02}.ini"), format!("\u{feff}{now}\n"));
        work.file(
            &format!("settings/{i:02}.import.ini"),
            format!("\u{feff}{file}"),
        );
        write_settings(&settings(&case(i, ".ini")), &case(i, ".own.ini")).unwrap();
    }

    let (from, to) = (install("transfer-from"), install("transfer-to"));
    change(&to);
    let profile = |name: &str| work.dir().join("profile").join(name);
    fs::create_dir_all(profile("")).unwrap();
    export_profile(&from, &profile("launcher.jaxeprofile")).unwrap();
    copy(from.dir(), &profile("from"));
    copy(to.dir(), &profile("to"));

    // The settings before the PowerShell launcher saves its result over them.
    let before: Vec<_> = (0..cases.len())
        .map(|i| settings(&case(i, ".ini")))
        .collect();
    let dir = work.dir().to_str().unwrap();
    testing::script("transfer.ps1", &["-Cases", dir, "-TitleId", TITLE]);

    for (i, now) in before.iter().enumerate() {
        let what = &cases[i];
        assert_eq!(
            text_of(&case(i, ".own.ini")),
            text_of(&case(i, ".export.ini")),
            "export of {what:?}"
        );
        let accepted = read_settings(&case(i, ".import.ini"), now).unwrap();
        let next = apply_settings(now, &accepted);
        let theirs = json(&case(i, ".json"));
        assert_eq!(theirs["Count"], accepted.len(), "import of {what:?}");
        for pair in theirs["Settings"].as_array().unwrap() {
            let key = pair[0].as_str().unwrap();
            let own = next.iter().find(|(k, _)| k.eq_ignore_ascii_case(key));
            // The other launcher's list writes an amount set by hand with its unit.
            let amount = |value: &str| value.trim_end_matches(" MB").to_owned();
            let (own, theirs) = (own.unwrap().1, pair[1].as_str().unwrap());
            assert_eq!(amount(own), amount(theirs), "{key} after {what:?}");
        }
    }

    // The same profile, whoever wrote it.
    let own = json(&profile("launcher.jaxeprofile"));
    let theirs = json(&profile("powershell.jaxeprofile"));
    for part in ["Version", "Title", "Files", "Profile", "Launcher", "Slots"] {
        assert_eq!(own[part], theirs[part], "{part}");
    }
    assert_eq!(
        own.as_object().unwrap().len(),
        theirs.as_object().unwrap().len()
    );
    assert!(!own.to_string().contains("synthetic-key"));

    // The other launcher's import of this one's file, and this one's import of the other's.
    import_profile(&to, &profile("powershell.jaxeprofile")).unwrap();
    let mut here = files(&to);
    let ini = to.dir().join("jaxe/jaxe.ini");
    let there = profile("to");
    for (name, content) in &mut here {
        let other = there.join(name);
        if name.ends_with("jaxe.ini") {
            assert_eq!(settings(&ini), settings(&other));
        } else if name.ends_with(".json") {
            assert_eq!(json(&to.dir().join(name)), json(&other), "{name}");
        } else {
            assert_eq!(*content, fs::read(&other).unwrap(), "{name}");
        }
    }
    assert!(here.contains_key("jaxe/mods/order.ini") && here.contains_key("jaxe/profiles.json"));
    let backups = fs::read_dir(there.join("jaxe/profile-backups")).unwrap();
    assert_eq!(backups.count(), 1, "the other launcher imported it");
}
