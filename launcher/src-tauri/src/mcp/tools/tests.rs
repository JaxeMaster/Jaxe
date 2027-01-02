use std::fs;

use super::*;
use crate::hardware::{Gen, Hardware};
use crate::schema::schema;
use crate::testing::{self, Test};

const KEY: &str = "jxt_0123456789abcdef0123";

/// An install with these lines in `jaxe.ini`, on a PC with a Radeon card.
fn install(name: &str, lines: &str) -> Test {
    let test = testing::ctx(name);
    let private = format!("TesterKey={KEY}\r\nTesterName=PlantedName\r\n");
    test.file("jaxe/jaxe.ini", format!("{private}{lines}"));
    test.machine.set(Hardware {
        is_amd: true,
        generation: Gen::Rdna4,
        ..Hardware::default()
    });
    test
}

fn call(test: &Test, name: &str, arguments: Value) -> Result<Value, String> {
    let tools = Tools::over(Level::Play, Some(test.ctx.clone()));
    let Value::Object(arguments) = arguments else {
        panic!("arguments are an object");
    };
    let stop = AtomicBool::new(false);
    let found = tools.call(find(name).unwrap(), arguments, &stop)?;
    let answer = match found {
        Found::Data(data) => data,
        Found::Text(text) => text.into(),
    };
    let text = answer.to_string();
    assert!(
        !text.contains(KEY) && !text.contains("PlantedName"),
        "{text}"
    );
    Ok(answer)
}

fn change(test: &Test, changes: &[(&str, &str)]) -> Result<Value, String> {
    let changes: Vec<_> = changes
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect();
    call(test, "change_settings", json!({ "changes": changes }))
}

fn file(test: &Test) -> String {
    fs::read_to_string(test.install.ini()).unwrap()
}

#[test]
fn several_settings_change_with_what_belongs_to_them_and_old_and_new_are_told() {
    let test = install("mcp-change", "FrameGen=Off\r\n");
    let answer = change(
        &test,
        &[
            ("framegen", "xess 5x (amd-nr)"),
            ("StreamBudget", "2050 mb"),
        ],
    );
    let changed = answer.unwrap()["changed"].clone();
    let told: Vec<_> = changed.as_array().unwrap().iter().collect();
    let of = |key: &str| {
        let row = told.iter().find(|row| row["key"] == key).unwrap();
        (row["old"].as_str().unwrap(), row["new"].as_str().unwrap())
    };
    assert_eq!(of("FrameGen"), ("Off", "XeSS 5x (AMD-NR)"));
    assert_eq!(of("AmdNrFgMode"), ("Off", "XeFG 5x"));
    assert_eq!(of("StreamBudget"), ("Auto", "2050 MB"));
    assert_eq!(told.len(), 3);
    let settings = test.settings();
    assert_eq!(settings.get("AmdNrFgMode"), "XeFG 5x");
    assert_eq!(test.store.raw("TesterKey").as_deref(), Some(KEY));
}

#[test]
fn the_order_in_the_list_does_not_matter() {
    let test = install("mcp-order", "AmdNrEnabled=On\r\nAmdNrQuickNr=On\r\n");
    // The first waits for the last, which would turn the runtime off too.
    let changes = [
        ("AmdNrPasses", "3"),
        ("AmdNrRuntime", "Auto"),
        ("AmdNrQuickNr", "Off"),
    ];
    change(&test, &changes).unwrap();
    for (key, value) in changes {
        assert_eq!(test.settings().get(key), value, "{key}");
    }
}

#[test]
fn one_change_that_cannot_be_keeps_all_of_them_out() {
    let test = install("mcp-none", "Upscaler=Off\r\n");
    let before = file(&test);
    let good = ("FrameRate", "60");
    for (bad, why) in [
        (("FrameRates", "60"), "Settings with a similar name"),
        (("Upscaler", "DLSS"), "`FSR`"),
        (("UpscaleQuality", "Quality"), "Upscaler"),
        (("AmdNrPasses", "2"), "AmdNrQuickNr"),
        (("Ultrawide", "3440x1440 (21:9)"), "`Resolution`"),
        (("TesterKey", "x"), "There is no setting"),
        (("GameDir", "x"), "There is no setting"),
        (("StreamBudget", "0 MB"), "2050 MB"),
        (("FrameRate", "90"), "twice"),
        (("Extra", "JAXE_LOG=c:log.txt"), "consent"),
        (("Extra", r"JAXE_A=\\host\x"), "consent"),
        (("Extra", "JAXE_A=<redacted>"), "There is no entry"),
        (("Extra", "JAXE_COOP_PEER=203.0.113.9"), "consent"),
        (("Extra", "jaxe_coop=1"), "co-op"),
        (("Extra", "JAXE_OWN=Word"), "does not know"),
        (("Extra", "JAXE_A=1\nJAXE_B=2"), "one line"),
        (("Theme", "Red\r\nTesterKey=x"), "cannot be"),
    ] {
        let refused = change(&test, &[good, bad]).unwrap_err();
        assert!(refused.contains(why), "{bad:?}: {refused}");
        assert_eq!(file(&test), before, "{bad:?}");
    }
    let both = [("FrameGen", "XeSS 2x"), ("AmdNrFgMode", "FSR-FG 2x")];
    assert!(change(&test, &both).unwrap_err().contains("together"));
    for wrong in [
        json!({}),
        json!({ "changes": [] }),
        json!({ "changes": [["Upscaler", "FSR"]] }),
        json!({ "changes": [{ "key": "FrameRate", "value": 60 }] }),
    ] {
        call(&test, "change_settings", wrong).unwrap_err();
    }
    assert_eq!(file(&test), before);
}

#[test]
fn what_an_assistant_added_it_can_see_and_take_out_again() {
    let test = install("mcp-own", "Extra=JAXE_VSYNC=1\r\n");
    for own in ["JAXE_FRAME_RATE=60", "JAXE_NOBODY_KNOWS=1"] {
        change(&test, &[("Extra", &format!("JAXE_VSYNC=1;{own}"))]).unwrap();
        let shown = call(&test, "get_setting", json!({ "key": "Extra" })).unwrap();
        assert_eq!(shown["value"], format!("JAXE_VSYNC=1;{own}"));
        change(&test, &[("Extra", "JAXE_VSYNC=1")]).unwrap();
        assert_eq!(test.settings().get("Extra"), "JAXE_VSYNC=1");
    }
}

/// Without the file nobody knows what has to be hidden.
#[test]
fn nothing_is_read_while_the_testers_name_is_not_known() {
    let test = install("mcp-locked", "TesterName=Zed Testperson\r\n");
    let log = "Zed Testperson was here\n";
    test.file("jaxe/logs/run-20261220-200000.log.err", log);
    let read = || {
        let tools = ["read_log", "status", "preview_launch", "list_settings"];
        tools.map(|tool| call(&test, tool, json!({})))
    };
    #[cfg(unix)]
    let allow = |mode| {
        use std::os::unix::fs::PermissionsExt;
        let rights = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(test.install.ini(), rights).unwrap();
    };
    #[cfg(unix)]
    allow(0o000);
    // Another program has it and lets nobody read it.
    #[cfg(windows)]
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::File::options();
        options.read(true).share_mode(0).open(test.install.ini())
    };
    let locked = read();
    #[cfg(unix)]
    allow(0o600);
    #[cfg(windows)]
    drop(held.unwrap());
    for answer in locked {
        assert!(answer.unwrap_err().contains("jaxe.ini"));
    }
    for answer in read() {
        assert!(!answer.unwrap().to_string().contains("Zed"));
    }
}

#[test]
fn a_private_switch_is_never_shown_and_never_lost() {
    const SAVED: &str = concat!(
        r"Extra=JAXE_VSYNC=1; JAXE_DATA_DIR=D:\PlantedFolder ;JAXE_OWN=PlantedWord;",
        "JAXE_LEAVE_OUT=11276d0c8bbe180a;MY_PASS=Planted1;Planted2",
    );
    let test = install("mcp-private", SAVED);
    let shown = concat!(
        "JAXE_VSYNC=1;JAXE_DATA_DIR=<redacted>;JAXE_OWN=<redacted>;",
        "JAXE_LEAVE_OUT=11276d0c8bbe180a;MY_PASS=<redacted>;<redacted>",
    );
    let setting = call(&test, "get_setting", json!({ "key": "Extra" })).unwrap();
    assert_eq!(setting["value"], shown);
    let list = call(&test, "list_settings", json!({})).unwrap();
    assert!(!list.to_string().contains("Planted"), "{list}");

    let less = change(&test, &[("Extra", "JAXE_VSYNC=0;JAXE_OWN=<redacted>")]);
    assert!(less.unwrap_err().contains("JAXE_DATA_DIR=<redacted>"));
    call(&test, "reset_settings", json!({ "keys": ["Extra"] })).unwrap_err();

    let new =
        "JAXE_OWN=<redacted>;<redacted>;JAXE_DATA_DIR=<redacted>;MY_PASS=<redacted>;JAXE_VSYNC=0";
    let answer = change(&test, &[("Extra", new)]).unwrap();
    assert_eq!(answer["changed"][0]["old"], shown);
    assert_eq!(answer["changed"][0]["new"], new);
    assert_eq!(
        test.settings().get("Extra"),
        r"JAXE_OWN=PlantedWord;Planted2;JAXE_DATA_DIR=D:\PlantedFolder;MY_PASS=Planted1;JAXE_VSYNC=0"
    );
    // What a player took from a report has no value behind it, and stays as it is.
    let pasted = install("mcp-pasted", "Extra=JAXE_OWN=<redacted>\r\n");
    change(&pasted, &[("Extra", "JAXE_OWN=<redacted>;JAXE_VSYNC=0")]).unwrap();
    assert_eq!(
        pasted.settings().get("Extra"),
        "JAXE_OWN=<redacted>;JAXE_VSYNC=0"
    );
}

#[test]
fn named_settings_go_back_to_their_defaults_and_others_stay() {
    let test = install(
        "mcp-reset",
        "Upscaler=XeSS\r\nUltrawide=3440x1440 (21:9)\r\nVignette=On\r\nExtra=JAXE_VSYNC=1\r\n",
    );
    let keys = json!({ "keys": ["Upscaler", "resolution", "Extra", "FrameRate"] });
    let answer = call(&test, "reset_settings", keys).unwrap();
    let changed = answer["changed"].as_array().unwrap();
    let keys: Vec<_> = changed.iter().map(|row| &row["key"]).collect();
    assert_eq!(keys, ["Resolution", "Upscaler", "Extra"]);
    assert_eq!(changed[0]["old"], "3440x1440 (21:9)");
    let settings = test.settings();
    assert_eq!(settings.get("Upscaler"), "Profile");
    assert_eq!(settings.get("Ultrawide"), "Off");
    assert_eq!(settings.get("Extra"), "");
    assert_eq!(settings.get("Vignette"), "On");
    for keys in [
        json!(["Theme"]),
        json!(["Nothing"]),
        json!([]),
        json!("Upscaler"),
    ] {
        call(&test, "reset_settings", json!({ "keys": keys })).unwrap_err();
    }
}

#[test]
fn settings_are_found_by_page_words_and_change() {
    let test = install("mcp-list", "Upscaler=XeSS\r\n");
    let list = |arguments: Value| {
        let answer = call(&test, "list_settings", arguments).unwrap();
        let rows = answer["settings"].as_array().unwrap();
        assert_eq!(answer["count"], rows.len());
        let keys = rows
            .iter()
            .map(|row| row["key"].as_str().unwrap().to_owned());
        keys.collect::<Vec<_>>()
    };
    let all = list(json!({}));
    assert_eq!(all.len(), 140);
    assert!(all.iter().any(|key| key == "AddProne"));
    assert!(list(json!({ "search": "Spotify" })).is_empty());
    call(&test, "get_setting", json!({ "key": "AddSpotify" })).unwrap_err();
    change(&test, &[("AddSpotify", "On")]).unwrap_err();
    assert_eq!(list(json!({ "page": "play" })), ["CheckUpdatesOnPlay"]);
    assert_eq!(list(json!({ "page": "Controls" })).len(), 3);
    assert!(list(json!({ "search": "DLSS5" })).contains(&"AmdNrQuickNr".to_owned()));
    assert_eq!(list(json!({ "changed_only": true })), ["Upscaler"]);
    assert!(list(json!({ "search": "nothing has this" })).is_empty());
    for wrong in [
        json!({ "page": "Fixes" }),
        json!({ "page": 1 }),
        json!({ "changed_only": "yes" }),
        json!({ "sort": "name" }),
    ] {
        call(&test, "list_settings", wrong).unwrap_err();
    }
}

#[test]
fn without_a_file_the_defaults_are_named_as_such_and_nothing_is_written() {
    let test = install("mcp-no-file", "");
    fs::remove_file(test.install.ini()).unwrap();
    let setting = call(&test, "get_setting", json!({ "key": "Upscaler" })).unwrap();
    assert!(setting["note"].as_str().unwrap().contains("defaults"));
    change(&test, &[("Upscaler", "FSR")]).unwrap_err();
    assert!(!test.store.exists());
}

#[test]
fn every_setting_has_a_name_and_an_explanation_and_values_the_launcher_takes() {
    let defaults = crate::settings::Settings::read(&crate::ini::Document::parse(""));
    for place in settings::places() {
        assert_ne!(settings::name(&place), "", "{}", place.key);
        assert!(settings::help(&place).len() > 10, "{}", place.key);
        for choice in place.choices {
            for (key, value) in rules::picked(&place, choice, &defaults) {
                let taken = schema().accept(key, &value);
                assert_eq!(taken.as_ref(), Some(&value), "{} {choice}", place.key);
            }
        }
    }
}

#[test]
fn a_value_that_was_set_is_the_one_that_is_read() {
    let test = install("mcp-values", "");
    for (key, written, read) in [
        ("Resolution", "3440x1440 (21:9)", "3440x1440 (21:9)"),
        ("Resolution", "4k", "4K"),
        ("Language", "German", "Deutsch (German)"),
        ("Language", "deutsch", "Deutsch (German)"),
        ("Language", "English", "English"),
        ("CheckUpdatesOnPlay", "on", "On"),
        ("D_exposure", "+0.50 EV", "+0.5"),
        ("AmdNrQuickNr", "AMD-NR", "On"),
        ("StreamBudget", "1650", "1650 MB"),
    ] {
        change(&test, &[(key, written)]).unwrap();
        let now = call(&test, "get_setting", json!({ "key": key })).unwrap();
        assert_eq!(now["value"], read, "{key}");
        assert!(now["choices"].as_array().unwrap().contains(&read.into()));
    }
    let again = change(&test, &[("StreamBudget", "1650 MB")]).unwrap();
    assert_eq!(again["changed"], json!([]));
}

#[test]
fn a_saved_native_mochi_is_told_as_it_is_and_can_be_changed() {
    let test = install(
        "mcp-mochi",
        "AmdNrQuickNr=native mochi\r\nAmdNrRuntime=Off\r\n",
    );
    let get = || call(&test, "get_setting", json!({ "key": "AmdNrQuickNr" })).unwrap();
    let now = get();
    assert_eq!(
        (&now["value"], &now["choices"]),
        (&json!("Native Mochi"), &json!(["Off", "On"]))
    );
    assert!(now["no_effect"].as_str().unwrap().contains("counts as Off"));
    assert!(change(&test, &[("AmdNrQuickNr", "Native Mochi")]).is_err());
    let answer = change(&test, &[("AmdNrQuickNr", "Off")]).unwrap();
    let told = json!([{ "key": "AmdNrQuickNr", "name": now["name"], "old": "Native Mochi", "new": "Off" }]);
    assert_eq!(answer["changed"], told);
    assert_eq!(get()["no_effect"], Value::Null);
}

#[test]
fn a_long_log_is_read_from_its_end() {
    let test = install("mcp-log", "");
    let empty = call(&test, "read_log", json!({}));
    assert!(empty.unwrap_err().contains("never started"));
    let mut log: String = (1..=900).map(|n| format!("line {n}\r\n")).collect();
    log += &format!(
        "{}\r\nwho PlantedName is\r\nTesterKey={KEY}\r\n",
        "x".repeat(5000)
    );
    log += "Error: Jaxe requires D3D12 enhanced barriers (0x887A0004).\r\n";
    test.file("jaxe/logs/run-20261224-101010-000.log.err", log);
    let read = |arguments| {
        call(&test, "read_log", arguments)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    };
    let end = read(json!({ "lines": 6 }));
    assert!(end.contains("The launcher says: "), "{end}");
    assert!(end.contains("Lines 899 to 904 of 904"), "{end}");
    assert!(
        end.contains("line 899\nline 900\n") && end.contains("x [cut]"),
        "{end}"
    );
    assert!(end.contains("who <redacted> is"), "{end}");
    assert!(end.ends_with("\"skip\": 6."), "{end}");
    let before = read(json!({ "lines": 2, "skip": 6 }));
    assert!(before.contains("line 897\nline 898\n"), "{before}");
    assert!(read(json!({ "skip": 5000 })).contains("leaves out all"));
    for wrong in [
        json!({ "lines": 0 }),
        json!({ "lines": 501 }),
        json!({ "skip": -1 }),
    ] {
        call(&test, "read_log", wrong).unwrap_err();
    }
    let long = "y".repeat(500) + "\n";
    test.file(
        "jaxe/logs/run-20261224-101010-000.log.err",
        long.repeat(400),
    );
    assert!(read(json!({ "lines": 500 })).len() < 50_000);
}

#[test]
fn each_level_has_the_tools_of_those_before_it() {
    let of = |level| Tools::over(level, None).list(Version::V2026_07_28).len();
    assert_eq!(Level::ALL.map(of), [8, 10, 12]);
    let read = Tools::over(Level::Read, None);
    let stop = AtomicBool::new(false);
    for tool in &ALL {
        let why = read.call(tool, Map::new(), &stop).err().unwrap();
        let is_level = why.contains("is not allowed here");
        assert_eq!(is_level, tool.needs > Level::Read, "{}: {why}", tool.name);
    }
}

#[test]
fn each_version_gets_what_it_knows_of_a_tool() {
    let tools = Tools::over(Level::Play, None);
    for (version, fields) in [
        (
            Version::V2024_11_05,
            vec!["description", "inputSchema", "name"],
        ),
        (
            Version::V2025_03_26,
            vec!["annotations", "description", "inputSchema", "name"],
        ),
        (
            Version::V2025_06_18,
            vec!["annotations", "description", "inputSchema", "name", "title"],
        ),
    ] {
        for tool in tools.list(version) {
            let mut names: Vec<_> = tool.as_object().unwrap().keys().collect();
            names.sort();
            assert_eq!(names, fields);
        }
    }
    let data = || Ok(json!({ "a": 1 }).into());
    let old = result(data(), Version::V2025_03_26);
    assert_eq!(old["content"][0]["text"], r#"{"a":1}"#);
    assert!(old.get("structuredContent").is_none());
    assert_eq!(
        result(data(), Version::V2025_06_18)["structuredContent"]["a"],
        1
    );
}

#[test]
fn upscaler_and_taa_edits_follow_the_window_and_reject_conflicting_requests() {
    let test = install("mcp-upscale", "Taa=Off\r\nFrameGen=Off\r\n");
    change(&test, &[("Upscaler", "FSR")]).unwrap();
    assert_eq!(test.settings().get("Taa"), "Default");
    change(&test, &[("Taa", "Native TAA (no upscaler)")]).unwrap();
    assert_eq!(test.settings().get("Upscaler"), "Off");
    change(&test, &[("Upscaler", "XeSS"), ("Taa", "Off")]).unwrap_err();
    assert_eq!(test.settings().get("Upscaler"), "Off");
    change(&test, &[("Upscaler", "XeSS"), ("Taa", "Default")]).unwrap();
    assert_eq!(test.settings().get("Upscaler"), "XeSS");
    assert_eq!(test.settings().get("Taa"), "Default");
}
