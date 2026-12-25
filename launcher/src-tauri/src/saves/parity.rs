//! The save functions of `release/jaxe.ps1` and the ones here do the same work on twins of made-up folders. What they
//! say and what they leave must be the same. The cases share a few runs of PowerShell, which takes long to start.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

use regex::Regex;
use serde_json::json;

use super::sources::{Homes, Source};
use super::tests::{Files, TITLE, account_in, content, set_runs, slot, with_game};
use super::tree::Lock;
use super::*;
use crate::testing::{self, Test};
use crate::text::Arg;
use crate::ui::{Console, Script, Stop};

mod cases;
use cases::{Case, FIRST, SECOND, cases, data, unfinished};

/// What `tools/saves.ps1` does for a step.
fn ours(test: &Test, step: &str) -> String {
    let mut words = step.splitn(3, ' ');
    let (word, one, two) = (
        words.next().unwrap_or_default(),
        words.next().unwrap_or_default(),
        words.next(),
    );
    let rest = step
        .split_once(' ')
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let ui = Script::default();
    let result = match word {
        "import" => place(test).and_then(|p| import::run(&p, Path::new(one), false, &ui)),
        "restore" => place(test).and_then(|p| import::run(&p, Path::new(one), true, &ui)),
        "restore-newest" => place(test).and_then(|p| {
            let newest = sources::backups(&p)
                .into_iter()
                .max_by_key(|s| s.path.clone());
            import::run(&p, &newest.unwrap().path, true, &ui)
        }),
        "bundled" => install_bundled(test),
        "backup" => backup_before_start(test).flatten(),
        "migrate" => initialize_title(test, TITLE),
        "export" => place(test).and_then(|p| portable::export(&p, Path::new(one), &ui)),
        "benchmark" => initialize_benchmark(test, Path::new(one)),
        "reset-game" => tools::reset_game(test, &ui),
        "runs" => {
            set_runs(one == "yes");
            Ok(())
        }
        "profile" => set_identity(test, &active_identity(test), false),
        "new" => profiles::create(&test.install, rest, None, &ui)
            .and_then(|id| set_identity(test, &id, true)),
        "copy" => profiles::create(&test.install, one, Some(&place(test).unwrap()), &ui)
            .and_then(|id| set_identity(test, &id, true)),
        "rename" => profiles::rename(&test.install, one, two.unwrap())
            .and_then(|()| set_identity(test, one, true)),
        "select" => set_identity(test, one, true),
        "list" => return identity_list(test),
        "names" => {
            let all = profiles::all(&test.install).unwrap();
            let all: Vec<_> = all.iter().map(|p| format!("{}={}", p.id, p.name)).collect();
            return all.join("|");
        }
        "account" => return account(test),
        "sources" => {
            let dir = test.dir();
            let homes = Homes {
                known: vec![dir.join("jaxe"), dir.to_owned()],
                around: Some(dir.to_owned()),
                apps: ["local", "roaming", "LocalLow"].map(|n| dir.join(n)).into(),
            };
            return listed(sources::others(&place(test).unwrap(), &homes), true);
        }
        "backups" => return listed(sources::backups(&place(test).unwrap()), false),
        _ => panic!("no such step: {step}"),
    };
    match result {
        Ok(()) => ui.told().pop().unwrap_or_else(|| "nothing".to_owned()),
        Err(Stop::Cancelled) => "cancelled".to_owned(),
        Err(Stop::Failed(lines)) => {
            let lines: Vec<_> = lines.iter().map(Text::english).collect();
            let shown = matches!(word, "import" | "restore" | "restore-newest" | "reset-game");
            format!("{}{}", if shown { "" } else { "error: " }, lines.join("\n"))
        }
    }
}

fn listed(mut sources: Vec<Source>, dates: bool) -> String {
    sources.sort_by_key(|source| source.path.to_string_lossy().to_lowercase());
    let line = |source: &Source| {
        let name = match &source.name {
            Arg::Plain(name) => name.clone(),
            Arg::Text(text) => text.english(),
        };
        let date = chrono::DateTime::<chrono::Local>::from(source.date);
        let date = date.format("; %Y-%m-%d %H:%M:%S").to_string();
        let date = if dates { date.as_str() } else { "" };
        format!("{name}; {}; {}{date}", source.path.display(), source.slots)
    };
    sources.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// What a case said and left, without what is another one each time: the folder, ids and times.
#[derive(Debug, PartialEq)]
struct Outcome {
    said: Vec<String>,
    /// Several can have one name once the ids are taken out.
    files: BTreeMap<String, Vec<String>>,
}

fn outcome(dir: &Path, said: Vec<String>, loose: bool) -> Outcome {
    let patterns = [
        (
            r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            "GUID",
        ),
        (r"\b[0-9a-f]{32}\b", "ID"),
    ]
    .map(|(pattern, name)| (Regex::new(pattern).unwrap(), name));
    let mut files: Vec<(String, String)> = vec![];
    for (name, data) in expanded(dir) {
        let data = data.map_or_else(
            || "(empty)".to_owned(),
            |d| String::from_utf8_lossy(&d).into(),
        );
        let time = if name.ends_with("manifest") && !name.contains(".zip") {
            let time = fs::metadata(dir.join(&name)).unwrap().modified().unwrap();
            let time = time.duration_since(SystemTime::UNIX_EPOCH).unwrap();
            format!(" at {}", time.as_secs())
        } else {
            String::new()
        };
        files.push((name, data + &time));
    }
    // New backups by their order.
    let stamp = Regex::new(r"save-20[^0]\d{5}-\d{6}-\d{3}|save-202[1-9]\d{4}-\d{6}-\d{3}").unwrap();
    let texts = files.iter().map(|(name, _)| name).chain(&said);
    let mut stamps: Vec<String> = texts
        .flat_map(|text| stamp.find_iter(text).map(|m| m.as_str().to_owned()))
        .collect();
    stamps.sort();
    stamps.dedup();
    let known = [FIRST, SECOND];
    let plain = |text: &str| {
        let mut text = text.replace(&*dir.to_string_lossy(), "@");
        for (i, stamp) in stamps.iter().enumerate() {
            text = text.replace(stamp, &format!("save-#{i}"));
        }
        for (pattern, name) in &patterns {
            let replaced = pattern.replace_all(&text, |m: &regex::Captures| {
                let same = m[0].bytes().all(|b| b == m[0].as_bytes()[0]);
                let fixed = same || known.contains(&&m[0]) || m[0].starts_with("00000000-");
                if fixed {
                    m[0].to_owned()
                } else {
                    (*name).to_owned()
                }
            });
            text = replaced.into_owned();
        }
        text
    };
    let say = |text: String| {
        let text = plain(&text).replace('\\', "/").replace("\r\n", "\n");
        // `Install-BundledSave` only warns.
        if text.starts_with("warning: ") {
            return "nothing".to_owned();
        }
        match text.split_once(' ') {
            Some((first, _)) if loose => first.to_owned(),
            _ => text,
        }
    };
    let mut same: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, data) in &files {
        same.entry(plain(name)).or_default().push(plain(data));
    }
    same.values_mut().for_each(|all| all.sort());
    Outcome {
        said: said.into_iter().map(say).collect(),
        files: same,
    }
}

/// The content of the folder, with that of an exported file in place of the file.
fn expanded(dir: &Path) -> Files {
    let mut files = content(dir);
    let zip = dir.join("out.zip");
    if files.remove("out.zip").is_some() {
        let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let mut data = vec![];
            entry.read_to_end(&mut data).unwrap();
            files.insert(format!("out.zip/{}", entry.name()), Some(data));
        }
    }
    files
}

fn powershell(cases: &[serde_json::Value]) -> Vec<Vec<String>> {
    let dir = crate::files::TempDir::new("parity").unwrap();
    let [input, output] = ["cases.json", "out.json"].map(|name| dir.path().join(name));
    fs::write(&input, serde_json::to_vec(cases).unwrap()).unwrap();
    let args = [
        "-Cases",
        input.to_str().unwrap(),
        "-Out",
        output.to_str().unwrap(),
    ];
    testing::script("saves.ps1", &args);
    serde_json::from_slice(&fs::read(&output).unwrap()).unwrap()
}

/// In a folder with a short name: Windows PowerShell 5.1 cannot copy saves to paths of 260 characters and more, and the
/// backups of a save profile have up to 214 below this folder. In `%LOCALAPPDATA%` itself they have room.
fn twin(i: usize, side: &str) -> Test {
    let dir = std::env::temp_dir().join(format!("j{:x}{side}{i}", std::process::id()));
    let length = dir.to_string_lossy().encode_utf16().count();
    assert!(
        cfg!(not(windows)) || length < 260 - 214,
        "set TEMP to a folder with a shorter path than that of {}",
        dir.display()
    );
    with_game(testing::ctx_in(dir))
}

#[test]
fn both_launchers_say_and_leave_the_same() {
    let cases = cases();
    let twins: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(i, case)| {
            let [a, b] = ["p", "r"].map(|side| twin(i, side));
            for test in [&a, &b] {
                (case.make)(test.dir());
            }
            (case, a, b)
        })
        .collect();
    let steps = |case: &Case, test: &Test| -> Vec<String> {
        let dir = test.dir().to_string_lossy();
        case.steps
            .iter()
            .map(|step| step.replace('@', &dir))
            .collect()
    };
    let held = twins.iter().find(|(case, ..)| case.name == "held").unwrap();
    let locks = [&held.1, &held.2].map(|test| Lock::take(&data(test.dir())).unwrap());

    // In a few runs at once: PowerShell on macOS is slow with files in a large temporary folder.
    let said: Vec<Vec<String>> = std::thread::scope(|scope| {
        let runs = twins.chunks(twins.len().div_ceil(6)).map(|twins| {
            let list: Vec<_> = twins
                .iter()
                .map(|(case, a, _)| json!({ "dir": a.dir(), "steps": steps(case, a) }))
                .collect();
            scope.spawn(move || powershell(&list))
        });
        let runs: Vec<_> = runs.collect();
        runs.into_iter()
            .flat_map(|run| run.join().unwrap())
            .collect()
    });

    let mut wrong = vec![];
    for ((case, a, b), said) in twins.iter().zip(said) {
        set_runs(false);
        let ours: Vec<_> = steps(case, b).iter().map(|step| ours(b, step)).collect();
        set_runs(false);
        let theirs = outcome(a.dir(), said, case.loose);
        let ours = outcome(b.dir(), ours, case.loose);
        for (step, (theirs, ours)) in case.steps.iter().zip(theirs.said.iter().zip(&ours.said)) {
            if theirs != ours {
                wrong.push(format!(
                    "{} {step}\n  jaxe.ps1: {theirs}\n  here:     {ours}",
                    case.name
                ));
            }
        }
        let names: std::collections::BTreeSet<_> =
            theirs.files.keys().chain(ours.files.keys()).collect();
        for name in names {
            let [theirs, ours] = [&theirs, &ours].map(|side| side.files.get(name));
            if theirs != ours {
                wrong.push(format!(
                    "{} {name}\n  jaxe.ps1: {theirs:?}\n  here:     {ours:?}",
                    case.name
                ));
            }
        }
    }
    drop(locks);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // What one launcher exported, the other restores.
    let find = |name: &str| twins.iter().find(|(case, ..)| case.name == name).unwrap();
    let (_, theirs, ours) = find("export");
    let place = place(ours).unwrap();
    slot(&account_in(&place.saves()), "SARC0001", 9, "newer");
    import::run(&place, &theirs.dir().join("out.zip"), true, &Console).unwrap();
    let now = content(&place.here());
    assert!(now.keys().any(|name| name.ends_with("SARC0001~f3a9/v3/0")));
    assert!(!now.keys().any(|name| name.contains("v9")));
    assert_eq!(now["storage/state"].as_deref(), Some(&b"mine"[..]));
}

/// Different on purpose, see PORTING.md: for `Get-SaveSlots` a slot's folder without a version is a broken save, which
/// stops the backup before every start, hides the backups that hold one and refuses an export. Here it is no slot, as
/// for the engine. When the script changes, this fails and the case can join the others.
#[test]
fn a_slot_that_never_finished_a_save_stops_only_the_script() {
    let [theirs, ours] = ["p", "r"].map(|side| twin(900, side));
    for test in [&theirs, &ours] {
        unfinished(test.dir());
    }
    let steps = ["backups", "backup", "backups", "export @/out.zip"];
    let steps = |test: &Test| -> Vec<String> {
        let dir = test.dir().to_string_lossy();
        steps.iter().map(|step| step.replace('@', &dir)).collect()
    };
    let said = powershell(&[json!({ "dir": theirs.dir(), "steps": steps(&theirs) })]);
    let said = said.into_iter().next().unwrap();
    set_runs(false);
    let here: Vec<_> = steps(&ours)
        .iter()
        .map(|step| self::ours(&ours, step))
        .collect();
    let [theirs, ours] =
        [(&theirs, said), (&ours, here)].map(|(test, said)| outcome(test.dir(), said, false));

    let stopped = "error: No complete save version in SARC0004.";
    assert_eq!(theirs.said, ["", stopped, "", stopped]);
    let auto = "@/local/jaxe/backups/7952987A/auto";
    let old = format!("Before launch; {auto}/save-#0/saves; SARC0001");
    let both = format!("{old}\nBefore launch; {auto}/save-#1/saves; SARC0001");
    assert_eq!(ours.said, [&old, "nothing", &both, "nothing"]);

    // The script left everything as it was. Here there are a backup and the exported file, each with the whole folder.
    let account = "saves/0009000000000001/00000000-0000-0000-0000-00007952987a";
    let made = |side: &Outcome, name: &str| side.files.contains_key(name);
    let copy = format!("{}/save-#1/{account}", &auto[2..]);
    for name in [
        format!("{copy}/SARC0001~f3a9/v3/0"),
        format!("{copy}/SARC0004~f3a9/v1.new/0"),
        format!("out.zip/{account}/SARC0001~f3a9/v3/0"),
        format!("out.zip/{account}/SARC0004~f3a9/v1.new/0"),
    ] {
        assert!(made(&ours, &name) && !made(&theirs, &name), "{name}");
    }
    let rest = |side: &Outcome| -> Vec<String> {
        let own = |name: &&String| !name.contains("save-#1") && !name.starts_with("out.zip");
        side.files.keys().filter(own).cloned().collect()
    };
    assert_eq!(rest(&ours), rest(&theirs));
}
