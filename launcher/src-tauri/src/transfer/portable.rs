//! The portable profile (`.jaxeprofile`): the launcher's choices and saved setups, the game's own settings, controls
//! and mod order in one JSON file. The PowerShell launcher reads and writes the same.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::settings_file::{self, same};
use crate::ctx::Ctx;
use crate::files;
use crate::ini::{Document, decode_text};
use crate::saves;
use crate::settings::Settings;
use crate::text;
use crate::title;
use crate::ui::{Done, Stop};

/// The most one of the files may have.
const LARGEST_FILE: u64 = 1 << 20;
const LARGEST_PROFILE: u64 = 16 << 20;

/// `$SeriesProfiles`.
const SERIES: [&str; 4] = ["RX 9000", "RX 7000", "RX 6000", "Other"];

/// The files of the game's own that go along, by their names in the profile, for the selected game.
struct Place {
    title: String,
    files: Vec<(&'static str, PathBuf)>,
}

/// `Get-PortablePaths`.
fn place(ctx: &Ctx, settings: &Settings) -> Done<Place> {
    let title = title::current(&ctx.install, settings).map(|(_, title)| title.id);
    let title = title
        .filter(|id| (1..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| Stop::from(text!("transfer.noGame")))?;
    let install = &ctx.install;
    let mut bindings = install.bindings();
    if !bindings.is_file() {
        bindings = install.shared().join("bindings.ini");
    }
    let order = install.root.join("mods").join("order.ini");
    let mut files = vec![("bindings.ini", bindings), ("order.ini", order)];
    let data = saves::data_root(ctx).join(&title);
    for name in [
        "settings.ini",
        "hud.ini",
        "profiles.ini",
        "pad.ini",
        "launcher-wrote.ini",
    ] {
        files.push((name, data.join(name)));
    }
    Ok(Place { title, files })
}

fn slots_file(ctx: &Ctx) -> PathBuf {
    ctx.install.root.join("profiles.json")
}

/// `Export-PortableProfile`.
pub fn export(ctx: &Ctx, path: &Path) -> Done {
    let settings = ctx.settings();
    let place = place(ctx, &settings)?;
    let mut texts = Map::new();
    for (name, file) in &place.files {
        if !file.is_file() {
            continue;
        }
        if files::is_link(file) || fs::metadata(file)?.len() > LARGEST_FILE {
            return Err(text!("transfer.invalidFile", *name).into());
        }
        texts.insert((*name).to_owned(), decode_text(&fs::read(file)?).into());
    }
    let slots = match fs::read(slots_file(ctx)) {
        Ok(bytes) => serde_json::from_str(&decode_text(&bytes))
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| Stop::from(text!("msg.slotInvalid")))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.into()),
    };
    let profile = json!({
        "Version": 1,
        "Title": place.title,
        "Files": texts,
        "Profile": settings.get("Profile"),
        "Launcher": settings_file::lines(&settings),
        "Slots": shared_slots(&slots, &settings, settings_file::has_mochi(ctx)),
    });
    let text = serde_json::to_string_pretty(&profile).map_err(io::Error::other)?;
    Ok(files::write_new(path, text.as_bytes())?)
}

/// `Get-PortableSlots`: the saved setups with choices only, without the switches and notes a slot may also hold.
fn shared_slots(slots: &Value, settings: &Settings, mochi: bool) -> Map<String, Value> {
    let mut shared = Map::new();
    for name in (1..=5).map(|number| format!("Slot{number}")) {
        let Some(values) = slots[&name]["Settings"].as_object() else {
            continue;
        };
        let mut kept = Map::new();
        for (key, value) in values {
            let value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            if let Some(key) = is_choice(key, &value, settings, mochi) {
                kept.insert(key.to_owned(), value.into());
            }
        }
        let plain = |c: &char| *c >= ' ';
        let own = slots[&name]["Name"].as_str().unwrap_or_default();
        let slot = json!({
            "Name": own.chars().filter(plain).collect::<String>(),
            "Settings": kept,
            "Profile": series(slots[&name]["Profile"].as_str()).unwrap_or("Auto"),
            "Extra": "",
        });
        shared.insert(name, slot);
    }
    shared
}

/// The key as the launcher writes it, when `value` is one of its choices.
fn is_choice(key: &str, value: &str, settings: &Settings, mochi: bool) -> Option<&'static str> {
    if key.eq_ignore_ascii_case("CrashData") {
        return None;
    }
    let line = Document::parse(&format!("{key}={value}"));
    let (key, choice) = settings_file::accept(&line, settings, mochi).pop()?;
    same(&choice, value).then_some(key)
}

/// `Auto` is left out: every caller has its own use for it.
fn series(profile: Option<&str>) -> Option<&'static str> {
    SERIES
        .into_iter()
        .find(|s| profile.is_some_and(|p| same(p, s)))
}

/// `Import-PortableProfile`: everything in the profile or nothing. Returns the folder with what was replaced.
pub fn import(ctx: &Ctx, path: &Path) -> Done<PathBuf> {
    // The settings are the last to be written, and there is nothing to put them in without the file.
    if !ctx.store.exists() {
        return Err(text!("app.missing").into());
    }
    let now = ctx.settings();
    let place = place(ctx, &now)?;
    let profile = read(path, &place.title)?;
    let mut pending = pending_files(&profile, &place)?;

    let lines: Vec<&str> = match &profile["Launcher"] {
        Value::String(line) => vec![line],
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    let mochi = settings_file::has_mochi(ctx);
    let accepted = settings_file::accept(&Document::parse(&lines.join("\n")), &now, mochi);
    if accepted.is_empty() {
        return Err(text!("transfer.noSettings").into());
    }
    let mut next = settings_file::apply(&now, &accepted);
    let profile_name = profile["Profile"].as_str();
    if profile_name.is_some_and(|p| same(p, "Auto")) {
        next.set("Profile", "Auto");
    } else if let Some(name) = series(profile_name) {
        next.set("Profile", name);
    }

    let slots = shared_slots(&profile["Slots"], &now, mochi);
    if !slots.is_empty() {
        let text = serde_json::to_string_pretty(&slots).map_err(io::Error::other)?;
        pending.push((slots_file(ctx), text));
    }
    let backup = back_up(ctx, &pending)?;
    replace(&pending, &backup, || settings_file::save(ctx, &now, &next))?;
    Ok(backup)
}

fn read(path: &Path, title: &str) -> Done<Value> {
    let mut bytes = vec![];
    File::open(path)?
        .take(LARGEST_PROFILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGEST_PROFILE {
        return Err(text!("transfer.tooLarge").into());
    }
    let is_ours = |p: &Value| p["Version"] == 1 && p["Title"] == title && !p["Launcher"].is_null();
    serde_json::from_str(&decode_text(&bytes))
        .ok()
        .filter(is_ours)
        .ok_or_else(|| text!("transfer.incompatible").into())
}

/// Where the texts of the profile go. A name that is not one of the known files refuses the whole profile, so nothing
/// in it can name a place of its own.
fn pending_files(profile: &Value, place: &Place) -> Done<Vec<(PathBuf, String)>> {
    let invalid = || Stop::from(text!("transfer.invalidRecord"));
    let texts = match &profile["Files"] {
        Value::Null => return Ok(vec![]),
        texts => texts.as_object().ok_or_else(invalid)?,
    };
    let mut pending: Vec<(PathBuf, String)> = vec![];
    for (name, text) in texts {
        let known = place.files.iter().find(|(n, _)| same(n, name));
        let (_, path) = known.ok_or_else(invalid)?;
        let text = text
            .as_str()
            .filter(|t| t.encode_utf16().count() as u64 <= LARGEST_FILE && !t.contains('\0'))
            .ok_or_else(invalid)?;
        if pending.iter().any(|(there, _)| there == path) {
            return Err(invalid());
        }
        pending.push((path.clone(), text.to_owned()));
    }
    Ok(pending)
}

/// Copies what is about to be replaced into a new folder of `profile-backups`.
fn back_up(ctx: &Ctx, pending: &[(PathBuf, String)]) -> Done<PathBuf> {
    let ini = ctx.install.ini();
    let there: Vec<&Path> = pending
        .iter()
        .map(|(path, _)| path.as_path())
        .chain([ini.as_path()])
        .filter(|path| path.is_file() || files::is_link(path))
        .collect();
    // A linked file belongs to something else, which would lose it.
    if there.iter().any(|path| files::is_link(path)) {
        return Err(text!("transfer.linkedFile").into());
    }
    let home = ctx.install.root.join("profile-backups");
    fs::create_dir_all(&home)?;
    let folder = home.join(super::new_name());
    fs::create_dir(&folder)?;
    for path in there {
        fs::copy(path, backup_of(path, &folder))?;
    }
    Ok(folder)
}

fn backup_of(path: &Path, folder: &Path) -> PathBuf {
    folder.join(path.file_name().unwrap_or_default())
}

/// Writes the files and then runs `last`. When one of them fails, those before it get their old content back.
fn replace(pending: &[(PathBuf, String)], backup: &Path, last: impl FnOnce() -> Done) -> Done {
    let mut done = vec![];
    let result = (|| {
        for (path, text) in pending {
            files::write_whole(path, text.as_bytes())?;
            done.push(path.as_path());
        }
        last()
    })();
    let Err(stop) = result else { return Ok(()) };
    let is_back = |path: &&Path| put_back(path, &backup_of(path, backup)).is_ok();
    if done.iter().rev().filter(|path| !is_back(path)).count() == 0 {
        return Err(stop);
    }
    let mut lines = match stop {
        Stop::Failed(lines) => lines,
        Stop::Cancelled => vec![],
    };
    lines.push(text!("transfer.notRestored", &backup.display()));
    Err(Stop::Failed(lines))
}

fn put_back(path: &Path, old: &Path) -> io::Result<()> {
    match fs::read(old) {
        Ok(content) => files::write_whole(path, &content),
        // It was not there before.
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::remove_file(path),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};

    const TITLE: &str = "1A2B3C4D";

    /// An install with a selected game and every file a profile takes along.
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
                "Theme=Gold\r\nProfile=RX 6000\r\nResolution=1440p\r\nGameDir={}\r\nTesterKey=synthetic-key\r\n\
                 Extra=JAXE_PRIVATE=1\r\n",
                game.display()
            ),
        );
        t.file("jaxe/bin/bindings.ini", "Jump=Space");
        t.file("jaxe/mods/order.ini", "First.dll=on");
        t.file(&data("settings.ini"), "[Video]\r\nHud=1\r\n");
        t.file(&data("pad.ini"), "A=X");
        t.file(
            "jaxe/profiles.json",
            r#"{"Slot1":{"Profile":"rx 7000","Extra":"JAXE_PRIVATE=2","Saved":"2026","Name":"Night\tdrive",
                "Settings":{"Resolution":"4K","TesterKey":"synthetic-key","CrashData":"On","Theme":"Nope"}},
                "Slot2":null,"Note":"private"}"#,
        );
        t
    }

    fn data(name: &str) -> String {
        format!("local/jaxe/data/{TITLE}/{name}")
    }

    fn text(t: &Test, path: &str) -> String {
        fs::read_to_string(t.dir().join(path)).unwrap()
    }

    /// Every file of the install with its content, but not the backups.
    fn all(t: &Test) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, found: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.ends_with("profile-backups") {
                    continue;
                }
                match path.is_dir() {
                    true => walk(&path, found),
                    false => found.push((path.clone(), fs::read(&path).unwrap())),
                }
            }
        }
        let mut found = vec![];
        walk(t.dir(), &mut found);
        found.sort();
        found
    }

    fn exported(t: &Test) -> Value {
        let path = t.dir().join("mine.jaxeprofile");
        let _ = fs::remove_file(&path);
        export(t, &path).unwrap();
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn import_value(t: &Test, profile: &Value) -> Done<PathBuf> {
        let path = t.file("theirs.jaxeprofile", profile.to_string());
        import(t, &path)
    }

    #[test]
    fn a_profile_holds_no_key_switch_or_folder_of_this_pc() {
        let t = install("portable-private");
        let profile = exported(&t);
        let text = profile.to_string();
        let folder = t.dir().file_name().unwrap().to_str().unwrap();
        for private in ["synthetic-key", "JAXE_PRIVATE", "private", "2026", folder] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        assert_eq!(
            profile["Slots"],
            json!({"Slot1": {"Name": "Nightdrive", "Settings": {"Resolution": "4K"},
                "Profile": "RX 7000", "Extra": ""}})
        );
        assert_eq!(profile["Files"]["settings.ini"], "[Video]\r\nHud=1\r\n");
    }

    #[test]
    fn an_import_brings_everything_back_and_keeps_what_it_replaced() {
        let t = install("portable-round");
        let profile = exported(&t);
        t.ctx
            .change(&[
                ("Resolution", "720p"),
                ("Profile", "Auto"),
                ("Extra", "JAXE_B=1"),
            ])
            .unwrap();
        t.file(&data("pad.ini"), "A=B");
        fs::remove_file(t.dir().join(data("settings.ini"))).unwrap();
        fs::remove_file(t.dir().join("jaxe/bin/bindings.ini")).unwrap();

        let backup = import_value(&t, &profile).unwrap();
        assert_eq!(text(&t, &data("pad.ini")), "A=X");
        assert_eq!(text(&t, &data("settings.ini")), "[Video]\r\nHud=1\r\n");
        // This install has no controls of its own in bin any more, so the shared ones are used.
        assert_eq!(text(&t, "local/jaxe/bindings.ini"), "Jump=Space");
        let s = t.settings();
        assert_eq!(
            (s.get("Resolution"), s.get("Profile")),
            ("1440p", "RX 6000")
        );
        assert_eq!(
            (s.get("Extra"), s.get("TesterKey")),
            ("JAXE_B=1", "synthetic-key")
        );
        assert_eq!(fs::read_to_string(backup.join("pad.ini")).unwrap(), "A=B");
        assert!(backup.join("jaxe.ini").is_file() && backup.join("profiles.json").is_file());
        assert!(!backup.join("settings.ini").exists());
    }

    #[test]
    fn a_profile_that_is_not_right_changes_nothing() {
        let t = install("portable-bad");
        let good = exported(&t);
        let before = all(&t);
        let with = |path: &str, value: Value| {
            let mut profile = good.clone();
            *profile.pointer_mut(path).unwrap() = value;
            profile
        };
        let cases = [
            (with("/Version", json!(2)), "Incompatible profile."),
            (with("/Title", json!("1a2b3c4d")), "Incompatible profile."),
            (with("/Launcher", json!(null)), "Incompatible profile."),
            (
                with("/Launcher", json!(["TesterKey=x", "GameDir=C:\\Bad"])),
                "No compatible settings.",
            ),
            (
                with("/Files", json!({"../x.ini": "a"})),
                "Invalid configuration record.",
            ),
            (
                with("/Files", json!({"C:\\x.ini": "a"})),
                "Invalid configuration record.",
            ),
            (
                with("/Files", json!({"pad.ini": 1})),
                "Invalid configuration record.",
            ),
            (
                with("/Files", json!({"pad.ini": "a\0b"})),
                "Invalid configuration record.",
            ),
            (
                with("/Files", json!({"pad.ini": "a", "PAD.INI": "b"})),
                "Invalid configuration record.",
            ),
            (
                with("/Files", json!(["pad.ini"])),
                "Invalid configuration record.",
            ),
            (
                with(
                    "/Files",
                    json!({"pad.ini": "x".repeat(LARGEST_FILE as usize + 1)}),
                ),
                "Invalid configuration record.",
            ),
            (json!("text"), "Incompatible profile."),
        ];
        for (profile, why) in cases {
            let Err(Stop::Failed(lines)) = import_value(&t, &profile) else {
                panic!("taken: {why}");
            };
            assert_eq!(lines[0].english(), why);
        }
        fs::remove_file(t.dir().join("theirs.jaxeprofile")).unwrap();
        assert_eq!(all(&t), before);
    }

    #[test]
    fn a_failure_half_way_puts_every_file_back() {
        let t = install("portable-half");
        let mut profile = exported(&t);
        profile["Files"] = json!({
            "bindings.ini": "Jump=J", "settings.ini": "new", "hud.ini": "new", "pad.ini": "A=B"
        });
        profile["Launcher"] = json!(["Resolution=4K"]);
        // A folder in the place of the last file: it cannot be replaced.
        fs::remove_file(t.dir().join(data("pad.ini"))).unwrap();
        fs::create_dir_all(t.dir().join(data("pad.ini/x"))).unwrap();
        let before = all(&t);
        let Err(Stop::Failed(_)) = import_value(&t, &profile) else {
            panic!("a folder was replaced");
        };
        fs::remove_file(t.dir().join("theirs.jaxeprofile")).unwrap();
        assert_eq!(all(&t), before);
    }

    #[test]
    fn settings_that_cannot_be_saved_put_the_files_back_too() {
        let t = install("portable-last");
        let path = t.dir().join(data("pad.ini"));
        let backup = t.dir().join("backup");
        fs::create_dir(&backup).unwrap();
        fs::copy(&path, backup.join("pad.ini")).unwrap();
        let new = t.dir().join(data("hud.ini"));
        let pending = [
            (path.clone(), "new".to_owned()),
            (new.clone(), "new".to_owned()),
        ];
        let busy = || Err(text!("app.saveBusy").into());
        assert_eq!(replace(&pending, &backup, busy), busy());
        assert_eq!(fs::read_to_string(&path).unwrap(), "A=X");
        assert!(!new.exists());
        // Without its backup the old content cannot come back, and the player is told where to look.
        fs::remove_file(backup.join("pad.ini")).unwrap();
        fs::create_dir(backup.join("pad.ini")).unwrap();
        let Err(Stop::Failed(lines)) = replace(&pending, &backup, busy) else {
            panic!("no error");
        };
        assert_eq!(lines[1], text!("transfer.notRestored", &backup.display()));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_neither_read_nor_replaced() {
        let t = install("portable-link");
        let profile = exported(&t);
        let other = t.file("other/pad.ini", "theirs");
        let pad = t.dir().join(data("pad.ini"));
        fs::remove_file(&pad).unwrap();
        std::os::unix::fs::symlink(&other, &pad).unwrap();
        let out = export(&t, &t.dir().join("again.jaxeprofile"));
        assert_eq!(out, Err(text!("transfer.invalidFile", "pad.ini").into()));
        assert_eq!(
            import_value(&t, &profile),
            Err(text!("transfer.linkedFile").into())
        );
        assert_eq!(fs::read_to_string(other).unwrap(), "theirs");
    }

    #[test]
    fn without_a_game_there_is_no_profile() {
        let t = testing::ctx("portable-no-game");
        let out = export(&t, &t.dir().join("x.jaxeprofile"));
        assert_eq!(out, Err(text!("transfer.noGame").into()));
    }
}
