//! Compares this area with the functions it is a port of: `tools/updates.ps1` runs the real ones on the same cases.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Value, json};

use super::releases::{Release, Version, listed};
use super::{check, notes, swap};
use crate::testing::{self, Test};
use crate::text;
use crate::text::Text;
use crate::ui::{Script, Stop};

const VERSIONS: &[&str] = &[
    "2026.12.24.1",
    "v2026.12.24.1",
    "V2026.12.9.2",
    "2026.12.09.2",
    "2026.12.24",
    "2026.12",
    "2026",
    "",
    "1.0",
    "1.0.0",
    "1.0.0.0",
    "1.0.0.1",
    "1.10",
    "1.9",
    "0.0",
    "1.2.3.4.5",
    "2026.12.24-beta",
    "2026.12.24.1 \n",
    " 1.2",
    "v.1.2",
    "vv1.2",
    "1..2",
    "1.2.",
    "1.99999999999",
    "1.2147483647",
    "1.2147483648",
    "jaxe-v1.2",
    "x1.2",
];

const HASH: &str = "sha256:27042f4e6eca7d0b2a7ee4026df2ecfa51d3339e6d122aa099118ecd8563bad9";
const GITHUB: &str = "https://github.com/JaxeMaster/Jaxe/releases/download";
const BACKUP: &str = "https://git.gtahub.st/MrEikka/jaxe/releases/download";

fn asset(name: &str, url: &str) -> Value {
    json!({ "name": name, "browser_download_url": url, "size": 80_000_000, "digest": HASH })
}

fn release_at(server: &str, tag: &str, number: &str) -> Value {
    let name = format!("jaxe-v{number}.zip");
    json!({
        "tag_name": tag,
        "name": format!("jaxe {tag}"),
        "body": "## Fixed\r\n- One\n\n- Two\r\n",
        "published_at": "2026-12-20T11:00:00Z",
        "draft": false,
        "prerelease": false,
        "assets": [
            asset(&name, &format!("{server}/{tag}/{name}")),
            asset("SHA256SUMS.txt", &format!("{server}/{tag}/SHA256SUMS.txt")),
        ],
    })
}

/// Releases as the servers have them, and with one thing wrong each.
fn releases() -> Vec<Value> {
    let good = || release_at(GITHUB, "v2026.12.24.1", "2026.12.24.1");
    let with = |change: &dyn Fn(&mut Value)| {
        let mut release = good();
        change(&mut release);
        release
    };
    let package = |field: &'static str, value: Value| {
        with(&|release| release["assets"][0][field] = value.clone())
    };
    vec![
        good(),
        release_at(GITHUB, "v2026.12.9.3", "2026.12.9.3"),
        release_at(GITHUB, "v2026.12.24.10", "2026.12.24.10"),
        release_at(GITHUB, "jaxe-v2026.11.30", "2026.11.30"),
        release_at(BACKUP, "v2026.12.20", "2026.12.20"),
        release_at(BACKUP, "v2027.1.1", "2027.1.1"),
        // Known by its tag alone.
        json!({ "tag_name": "v2027.2", "assets": [
            { "name": "jaxe-v2027.2.zip", "browser_download_url": format!("{GITHUB}/v2027.2/jaxe-v2027.2.zip") },
        ] }),
        // Twice in the list.
        good(),
        with(&|release| release["name"] = json!("v2026.12.24.1")),
        with(&|release| {
            release["body"] = Value::Null;
            release["published_at"] = Value::Null;
        }),
        with(&|release| release["draft"] = json!(true)),
        with(&|release| release["prerelease"] = json!(true)),
        with(&|release| release["assets"] = json!([])),
        with(&|release| {
            let twice = release["assets"][0].clone();
            release["assets"].as_array_mut().unwrap().push(twice);
        }),
        release_at(GITHUB, "linux-v2026.12.24.1", "2026.12.24.1"),
        release_at(GITHUB, "v2026.12.24.1-beta", "2026.12.24.1"),
        release_at(GITHUB, "v2026.12.24.1", "2026.12.23.1"),
        release_at(GITHUB, "v2026.99999999999", "2026.99999999999"),
        release_at(
            "https://github.com/Other/Jaxe/releases/download",
            "v2026.12.24.1",
            "2026.12.24.1",
        ),
        package("name", json!("JAXE-v2026.12.24.1.zip")),
        package(
            "browser_download_url",
            json!(format!("{GITHUB}/v1/jaxe-v2026.12.24.1.zip")),
        ),
        package(
            "browser_download_url",
            json!(format!("{GITHUB}/v2026.12.24.1/jaxe-v2026.12.24.1.zip?x")),
        ),
        package("size", json!(0)),
        package("size", Value::Null),
        package("digest", Value::Null),
        package("digest", json!("sha512:00")),
        package("digest", json!(format!("{HASH}0"))),
        package("digest", json!(HASH.to_uppercase())),
    ]
}

struct CheckCase {
    version: &'static str,
    /// The index in `releases()`, or an error.
    release: Result<usize, &'static str>,
    play: bool,
    press: &'static str,
}

fn checks() -> Vec<CheckCase> {
    let mut cases = vec![];
    for (version, release) in [
        ("2026.12.24.1", Ok(0)),
        ("2026.12.24", Ok(0)),
        ("2027.1", Ok(0)),
        ("", Ok(0)),
        ("a build", Ok(0)),
        ("2026.12.24.1", Ok(4)),
        ("2026.12.1", Ok(4)),
        ("2026.12.24.1", Ok(6)),
        ("2026.12.24.1", Ok(14)),
        ("2026.12.24.1", Err("No such host is known.")),
    ] {
        for play in [false, true] {
            for press in ["Yes", "No", "Cancel"] {
                cases.push(CheckCase {
                    version,
                    release,
                    play,
                    press,
                });
            }
        }
    }
    cases
}

type Files = &'static [(&'static str, &'static str)];

struct InstallCase {
    installed: Files,
    package: Files,
    build: &'static str,
    /// The new launcher does not start.
    fail: bool,
}

const INSTALLED: Files = &[
    ("jaxe.ps1", "old"),
    ("jaxe Launcher.exe", "old"),
    ("version.txt", "1.0"),
    ("jaxe.ini", "Theme=Red"),
    ("gone from the release.md", "old"),
    ("optiscaler/own.ini", "mine"),
    ("bin/jaxe.exe", "old"),
    ("bin/bindings.ini", "mine"),
    ("bin/shader-replace/a.dxil", "old"),
    ("bin/shader-replace/own/b.dxil", "mine"),
    ("mods/own.txt", "mine"),
];
const BINDINGS: &str = "bin/bindings.ini";
const BARE: Files = &[("jaxe.ps1", "old"), ("bin/jaxe.exe", "old")];
const PACKAGE: Files = &[
    ("jaxe.ps1", "new"),
    ("jaxe Launcher.exe", "new"),
    ("jaxe Launcher.cmd", "new"),
    ("version.txt", "0.9"),
    ("jaxe.ini", "Theme=Gold"),
    ("profiles.json", "{}"),
    ("winpos.json", "{}"),
    ("data/x", "new"),
    ("backups/x", "new"),
    ("cache/x", "new"),
    ("logs/x", "new"),
    ("ultrawide/x", "new"),
    ("mods/readme.txt", "new"),
    ("bin/mods/x", "new"),
    ("optiscaler/new.dll", "new"),
    ("launcher/01-start.ps1", "new"),
    ("bin/jaxe.exe", "new"),
    ("bin/bindings.ini", "new"),
    ("bin/shader-replace/a.dxil", "new"),
    ("bin/shader-replace/c/d.dxil", "new"),
];
const NO_ENGINE: Files = &[("jaxe.ps1", "new"), ("jaxe Launcher.cmd", "new")];
const NO_SHORTCUT: Files = &[("jaxe.ps1", "new"), ("bin/jaxe.exe", "new")];
const IN_THE_WAY: Files = &[
    ("jaxe.ps1", "old"),
    ("version.txt", "1.0"),
    ("jaxe Launcher.cmd/x", "mine"),
];

fn installs() -> Vec<InstallCase> {
    let case = |installed, package, build, fail| InstallCase {
        installed,
        package,
        build,
        fail,
    };
    vec![
        case(INSTALLED, PACKAGE, "2.0.0", false),
        case(INSTALLED, PACKAGE, "2.0.0", true),
        case(BARE, PACKAGE, "2.0", false),
        case(BARE, PACKAGE, "2.0", true),
        case(INSTALLED, NO_ENGINE, "2.0", false),
        case(INSTALLED, NO_SHORTCUT, "2.0", false),
        case(INSTALLED, PACKAGE, "2", false),
        case(IN_THE_WAY, PACKAGE, "2.0", false),
    ]
}

fn put_files(dir: &Path, files: Files) {
    for (path, content) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

/// Every file with its content. The folder for shaders that are kept has the time in its name.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, found);
                continue;
            }
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let name = match name.strip_prefix("backups/shaders-") {
                Some(rest) => {
                    let (time, file) = rest.split_once('/').unwrap();
                    assert!(time.len() == 19 && time.split('-').count() == 3, "{time}");
                    format!("backups/shaders-TIME/{file}")
                }
                None => name,
            };
            found.insert(name, fs::read_to_string(&path).unwrap());
        }
    }
    let mut found = BTreeMap::new();
    walk(dir, dir, &mut found);
    found
}

#[derive(Deserialize)]
struct Checked {
    told: Vec<String>,
    asked: Vec<String>,
    installed: bool,
    play: bool,
}

#[derive(Deserialize)]
struct Answers {
    versions: Vec<String>,
    sorted: Vec<String>,
    packages: Vec<[String; 2]>,
    listed: Vec<[String; 3]>,
    checks: Vec<Checked>,
    notes: Vec<String>,
    installs: Vec<String>,
}

/// What the PowerShell launcher makes of all cases, asked once.
struct Real {
    answers: Answers,
    /// The installs after it.
    trees: Vec<BTreeMap<String, String>>,
}

/// Notes of a release (its index in `releases()`), and files beside the launcher.
const NOTES: &[(i32, Files)] = &[
    (0, &[]),
    (8, &[]),
    (9, &[]),
    (
        0,
        &[
            ("RELEASE.md", " \n"),
            ("changelog.txt", "later"),
            ("RELEASE.txt", "\u{feff}# One\r\ntwo\n"),
        ],
    ),
];

fn real() -> &'static Real {
    static REAL: OnceLock<Real> = OnceLock::new();
    REAL.get_or_init(|| {
        let test = testing::ctx("updates-parity");
        let folder = |name: String, files: Files| -> PathBuf {
            let dir = test.dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            put_files(&dir, files);
            dir
        };
        let notes = NOTES.iter().enumerate().map(|(i, (release, files))| {
            json!({ "release": release, "root": folder(format!("notes-{i}"), files) })
        });
        let checks = checks().into_iter().map(|case| {
            let CheckCase { version, release, play, press } = case;
            json!({ "version": version, "release": release.ok(), "error": release.err(), "play": play, "press": press })
        });
        let installs = installs().into_iter().enumerate().map(|(i, case)| {
            json!({
                "root": folder(format!("root-{i}"), case.installed),
                "source": folder(format!("source-{i}"), case.package),
                "build": case.build,
                "fail": case.fail.then(|| text!("updates.noWindow").english()),
            })
        });
        let cases = json!({
            "versions": VERSIONS,
            "releases": releases(),
            "checks": checks.collect::<Vec<_>>(),
            "notes": notes.collect::<Vec<_>>(),
            "installs": installs.collect::<Vec<_>>(),
        });
        let input = test.file("in.json", cases.to_string());
        let out = test.dir().join("out.json");
        testing::script("updates.ps1", &["-In", input.to_str().unwrap(), "-Out", out.to_str().unwrap()]);
        let answers = serde_json::from_slice(&fs::read(out).unwrap()).unwrap();
        let count = self::installs().len();
        let trees = (0..count).map(|i| tree(&test.dir().join(format!("root-{i}")))).collect();
        Real { answers, trees }
    })
}

fn parsed() -> Vec<Release> {
    let parse = |release| serde_json::from_value(release).unwrap();
    releases().into_iter().map(parse).collect()
}

#[test]
fn versions_are_read_and_ordered_as_before() {
    let real = &real().answers;
    let own: Vec<_> = VERSIONS.iter().map(|text| Version::parse(text)).collect();
    let shown = |version: &Version| version.to_string();
    let texts: Vec<_> = own
        .iter()
        .map(|v| v.as_ref().map(shown).unwrap_or_default())
        .collect();
    assert_eq!(texts, real.versions);
    let mut sorted: Vec<_> = own.into_iter().flatten().collect();
    sorted.sort();
    assert_eq!(sorted.iter().map(shown).collect::<Vec<_>>(), real.sorted);
}

#[test]
fn the_same_releases_have_a_package_and_are_listed() {
    let real = &real().answers;
    let releases = parsed();
    for (i, release) in releases.iter().enumerate() {
        let url = |catalog| {
            release
                .package(catalog)
                .map(|p| p.asset.url.clone())
                .unwrap_or_default()
        };
        assert_eq!(
            [url(false), url(true)],
            real.packages[i],
            "{i}: {}",
            release.tag_name
        );
    }
    let list = listed(releases);
    let list: Vec<_> = list
        .into_iter()
        .map(|l| [l.number, l.day, l.release.page()])
        .collect();
    assert_eq!(list, real.listed);
    assert_eq!(list.len(), 4);
}

#[test]
fn a_check_asks_and_does_the_same() {
    let releases = parsed();
    for (case, real) in checks().iter().zip(&real().answers.checks) {
        let button = ["Yes", "No", "Cancel"]
            .iter()
            .position(|name| *name == case.press);
        // A question with Yes and No has no Cancel to press; that is the cross.
        let button = button.filter(|i| *i < 2 || real.asked == ["YesNoCancel"]);
        let ui = Script::answering(&[button]);
        let latest = match case.release {
            Ok(i) => Ok(releases[i].clone()),
            Err(error) => Err(std::io::Error::other(error)),
        };
        let mut installed = false;
        let play = check::decide(case.version, &ui, case.play, latest, |_| {
            installed = true;
            Ok(())
        });
        let what = format!(
            "{:?} with {:?}, {}, {}",
            case.release, case.version, case.play, case.press
        );
        assert_eq!(ui.told(), real.told, "{what}");
        assert_eq!(installed, real.installed, "{what}");
        if case.play {
            assert_eq!(play, Ok(real.play), "{what}");
        }
    }
}

#[test]
fn the_same_notes_are_shown() {
    let releases = parsed();
    let test = testing::ctx("updates-parity-notes");
    for ((i, files), real) in NOTES.iter().zip(&real().answers.notes) {
        put_files(&test.ctx.install.root, files);
        let text = match notes::local(&test.ctx.install.root) {
            Some(notes) => format!("OFFICIAL RELEASE NOTES ({})\n\n{}", notes.title, notes.text),
            None => {
                let notes = notes::of(&releases[*i as usize]);
                let day = notes
                    .day
                    .map(|day| format!("\nPublished: {day}"))
                    .unwrap_or_default();
                let none = "This release has no notes.".to_owned();
                let text = Some(notes.text)
                    .filter(|text| !text.is_empty())
                    .unwrap_or(none);
                format!("OFFICIAL RELEASE: {}{day}\n\n{text}", notes.title)
            }
        };
        assert_eq!(text, real.replace("\r\n", "\n"));
    }
}

fn installed(i: usize, case: &InstallCase) -> (Test, String) {
    let test = testing::ctx(&format!("updates-parity-{i}"));
    let root = &test.ctx.install.root;
    fs::remove_dir_all(root).unwrap();
    put_files(root, case.installed);
    let source = swap::prepare(root).unwrap();
    put_files(&source, case.package);
    let restart = || match case.fail {
        true => Err(text!("updates.noWindow").into()),
        false => Ok(()),
    };
    let result = swap::replace(root, &source, case.build, &|| Ok(()), &restart);
    let _ = swap::settle(root);
    let told = match result {
        Err(Stop::Failed(lines)) => lines.iter().map(Text::english).collect(),
        _ => String::new(),
    };
    (test, told)
}

#[test]
fn an_update_leaves_the_same_files_and_says_the_same() {
    let real = real();
    for (i, case) in installs().iter().enumerate() {
        let (test, told) = installed(i, case);
        let mut ours = tree(&test.ctx.install.root);
        if case.fail && !case.installed.iter().any(|file| file.0 == BINDINGS) {
            // Taking back leaves whatever can be the player's, and with it the file the release brought.
            assert!(ours.remove(BINDINGS).is_some());
        }
        assert_eq!(ours, real.trees[i], "{i}");
        let theirs = &real.answers.installs[i];
        // A folder in the way is noticed before anything changes here, so nothing has to be restored.
        let theirs = match theirs.split_once("] A directory is in the way") {
            Some((_, rest)) => format!("A directory is in the way{rest}"),
            None => theirs.clone(),
        };
        assert_eq!(told.replace('\\', "/"), theirs.replace('\\', "/"), "{i}");
    }
}
