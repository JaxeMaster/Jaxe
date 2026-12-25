//! Runs steps in both launchers and compares what they leave behind.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use crate::files::{TempDir, patiently, sha256};
use crate::hardware::{Gen, Hardware};
use crate::ini::Document;
use crate::launch::{Opti, Plan, Run};
use crate::pairs::Pairs;
use crate::settings::Settings;
use crate::testing;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Question, Stop, Ui};

use super::super::fetch::{State, Transfer, Transfers};
use super::super::models::walk;
use super::super::packages::{Id, Package};
use super::super::pins::{File, PINS, Pins};
use super::super::prepare::Start;
use super::super::{Kit, opti, sync, under};

pub fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// Of a text with a character for each byte.
pub fn bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u8).collect()
}

/// A folder in the steps. A backslash would mean something else in JSON, and Windows takes both.
fn place(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// A zip with these files.
pub fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let options = zip::write::SimpleFileOptions::default();
    for (name, content) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(&bytes(content)).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// What there is to download, and the pins that name it.
#[derive(Clone)]
pub struct Packages {
    pub files: Vec<(&'static str, Vec<u8>)>,
    /// Of files inside of the packages, and of the player's own DLL.
    pub native_dll: &'static str,
    pub native_extractor: &'static str,
    pub extractor: &'static str,
    pub input: &'static str,
}

impl Packages {
    /// With another file under the name.
    pub fn with(mut self, name: &'static str, content: Vec<u8>) -> Self {
        self.files.retain(|(n, _)| *n != name);
        self.files.push((name, content));
        self
    }

    pub fn pins(&self, dir: &TempDir, address: &str) -> Pins {
        let sha = |content: &[u8]| {
            let file = dir.path().join("hash");
            fs::write(&file, content).unwrap();
            leak(sha256(&file).unwrap())
        };
        let file = |name: &str, like: File| {
            let (_, content) = self.files.iter().find(|(n, _)| *n == name).unwrap();
            let url = leak(format!("{address}{name}"));
            File {
                url,
                sha: sha(content),
                ..like
            }
        };
        Pins {
            suite: file("suite.zip", PINS.suite),
            mochi: file("mochi.zip", PINS.mochi),
            launcher: file("launcher.exe", PINS.launcher),
            xess: file("xess.zip", PINS.xess),
            anr: file("anr.zip", PINS.anr),
            native: file("native.zip", PINS.native),
            native_dll: sha(&bytes(self.native_dll)),
            native_extractor: sha(&bytes(self.native_extractor)),
            extractor: sha(&bytes(self.extractor)),
            inputs: [sha(&bytes(self.input)), PINS.inputs[1]],
        }
    }
}

pub struct Case {
    pub name: &'static str,
    pub packages: Packages,
    /// See `Twin::step` and `Invoke-Step` in `tools/neural.ps1`. `{root}` is the install, `{shared}` the folder with the
    /// packages, which both sides see.
    pub steps: Vec<Value>,
}

/// Whoever plays: answers with the labels of buttons and files, and notes what they were told.
struct Player {
    root: PathBuf,
    answers: Mutex<Vec<String>>,
    said: Mutex<Vec<String>>,
    no_gui: bool,
}

impl Player {
    fn next(&self) -> String {
        let mut answers = self.answers.lock().unwrap();
        match answers.is_empty() {
            true => String::new(),
            false => answers.remove(0),
        }
    }

    fn note(&self, line: String) {
        self.said.lock().unwrap().push(line);
    }
}

impl Ui for Player {
    fn step(&self, _: Text, _: Option<f64>) {}

    fn ask(&self, question: Question) -> Option<usize> {
        let lines: Vec<_> = question.lines.iter().map(Text::english).collect();
        let labels: Vec<_> = question.buttons.iter().map(Text::english).collect();
        let names: Vec<_> = labels.iter().map(String::as_str).collect();
        let mut sorted = names.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        let sorted = sorted.join(", ");
        let buttons = match names[..] {
            ["OK"] => "OK",
            ["Yes", "No"] => "YesNo",
            _ => &sorted,
        };
        let kind = match question.kind {
            Kind::Info | Kind::Listing => "Information",
            Kind::Question => "Question",
            Kind::Warning => "Warning",
            Kind::Error => "Error",
        };
        self.note(format!("{kind}|{}|{buttons}", lines.join("\n")));
        if names == ["OK"] {
            return Some(0);
        }
        let answer = self.next();
        names.iter().position(|n| *n == answer)
    }

    fn toast(&self, glyph: &'static str, text: Text) {
        self.note(format!("toast {glyph}|{}", text.english()));
    }

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        Some(self.next())
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    }

    fn cancelled(&self) -> bool {
        // Stands for closing the launcher in the middle of something.
        self.root.join("stop").exists()
    }

    fn is_console(&self) -> bool {
        self.no_gui
    }
}

/// Package, file, address, SHA-256 and state.
type Job = (Id, PathBuf, String, String, String);

/// Background transfers that end when a step says so.
#[derive(Default)]
struct Jobs(Mutex<Vec<Job>>, PathBuf);

impl Transfers for Jobs {
    fn find(&self, id: Id, file: &Path) -> Option<Transfer> {
        let jobs = self.0.lock().unwrap();
        let (_, _, url, sha, state) = jobs.iter().find(|(i, f, ..)| *i == id && f == file)?;
        let state = match state.as_str() {
            "Error" => State::Failed,
            "Transferred" => State::Done,
            _ => State::Running,
        };
        let (url, sha) = (url.clone(), sha.clone());
        Some(Transfer { url, sha, state })
    }

    fn start(&self, package: &Package, file: &Path) -> Result<(), String> {
        let File { url, sha, .. } = package.file;
        let state = "Transferring".to_owned();
        let job = (package.id, file.into(), url.into(), sha.into(), state);
        self.0.lock().unwrap().push(job);
        Ok(())
    }

    fn complete(&self, id: Id, file: &Path) -> Result<(), String> {
        let url = self.find(id, file).unwrap().url;
        let name = url.rsplit('/').next().unwrap();
        fs::copy(self.1.join(name), file).map_err(|e| e.to_string())?;
        self.cancel(id, file)
    }

    fn cancel(&self, id: Id, _: &Path) -> Result<(), String> {
        self.0.lock().unwrap().retain(|(i, ..)| *i != id);
        Ok(())
    }
}

/// Serves the files of `dir`, or nothing while `online` is off. Ends with the test's process.
fn serve(dir: PathBuf, online: Arc<AtomicBool>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = [0; 4096];
            let n = stream.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..n]).into_owned();
            let name = request.split(' ').nth(1).unwrap_or("/")[1..].to_owned();
            let body = fs::read(dir.join(name))
                .ok()
                .filter(|_| online.load(Ordering::Relaxed));
            let status = if body.is_some() { "200 OK" } else { "503 No" };
            let body = body.unwrap_or_default();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    address
}

thread_local! {
    static IS_RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One case on this launcher's side, and the folder both sides are in.
struct Twin {
    dir: TempDir,
    kit: Kit,
    jobs: Jobs,
    online: Arc<AtomicBool>,
}

fn run_of(step: &Value) -> Run {
    match step["run"].as_str() {
        Some("bench") => Run::Bench { custom: false },
        Some("tune") => Run::Tune,
        _ => Run::Play,
    }
}

fn pairs(value: &Value) -> Pairs {
    let list = value.as_object().into_iter().flatten();
    list.map(|(k, v)| (k.as_str(), v.as_str().unwrap()))
        .collect()
}

pub fn plan(value: &Value) -> Plan {
    let opti = &value["opti"];
    Plan {
        env: pairs(&value["env"]),
        game: pairs(&value["game"]),
        opti: opti.is_object().then(|| Opti {
            mode: opti["Mode"].as_str().unwrap().into(),
            count: opti["Count"].as_u64().unwrap() as u32,
            upscaler: opti["Upscaler"].as_str().unwrap().into(),
            fsr31: opti["Fsr31"].as_bool().unwrap(),
        }),
        amdnr: value["amdnr"].is_object().then(|| pairs(&value["amdnr"])),
        ..Plan::default()
    }
}

impl Twin {
    fn new(case: &Case) -> Self {
        let dir = TempDir::new("twin").unwrap();
        // The temporary folder of macOS is behind a link, which only one side would resolve.
        let real = testing::real(dir.path());
        for name in ["packages", "a", "a-local", "b/bin", "b-local"] {
            fs::create_dir_all(real.join(name)).unwrap();
        }
        fs::create_dir(real.join("a").join("bin")).unwrap();
        for (name, content) in &case.packages.files {
            fs::write(real.join("packages").join(name), content).unwrap();
        }
        let online = Arc::new(AtomicBool::new(true));
        let address = serve(real.join("packages"), online.clone());
        let root = real.join("b");
        let kit = Kit {
            bin: root.join("bin"),
            amdnr: root.join("amdnr"),
            local: real.join("b-local"),
            pins: case.packages.pins(&dir, &address),
            is_running: |_| IS_RUNNING.get(),
            root,
        };
        Self {
            dir,
            kit,
            jobs: Jobs(Mutex::default(), real.join("packages")),
            online,
        }
    }

    /// The case for the other side, whose install is `a`.
    fn for_powershell(&self, case: &Case) -> Value {
        let real = testing::real(self.dir.path());
        let root = real.join("a");
        let shared = place(&real.join("packages"));
        let pins = &self.kit.pins;
        let file = |f: &File| json!({ "Ver": f.version, "Url": f.url, "Sha": f.sha });
        let steps = json!(case.steps).to_string();
        let steps = steps
            .replace("{root}", &place(&root))
            .replace("{shared}", &shared);
        json!({
            "name": case.name,
            "root": root,
            "local": real.join("a-local"),
            "packages": real.join("packages"),
            "pins": {
                "Suite": file(&pins.suite),
                "Mochi": file(&pins.mochi),
                "Launcher": file(&pins.launcher),
                "Xess": file(&pins.xess),
                "Anr": file(&pins.anr),
                "Native": file(&pins.native),
                "NativeDll": pins.native_dll,
                "NativeExtractor": pins.native_extractor,
                "Extractor": pins.extractor,
                "Inputs": pins.inputs,
            },
            "steps": serde_json::from_str::<Value>(&steps).unwrap(),
        })
    }

    /// `is_opened`: AMD-NR Launcher's stand-in should have run, which it does on its own time.
    fn step(&self, step: &Value, is_opened: bool) -> Value {
        let text = |name: &str| step[name].as_str().unwrap_or("");
        let flag = |name: &str| step[name].as_bool().unwrap_or(false);
        let kit = &self.kit;
        let place = if flag("local") { &kit.local } else { &kit.root };
        let path = under(place, &text("path").replace('/', "\\"));
        let answers = step["answers"].as_array().into_iter().flatten();
        let ui = Player {
            root: kit.root.clone(),
            answers: Mutex::new(answers.map(|a| a.as_str().unwrap().to_owned()).collect()),
            said: Mutex::default(),
            no_gui: flag("no_gui"),
        };
        let id = || serde_json::from_value::<Id>(step["id"].clone()).unwrap();
        let value = match text("op") {
            "write" => {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, bytes(text("text"))).unwrap();
                Value::Null
            }
            "remove" => {
                if path.is_dir() {
                    fs::remove_dir_all(path).unwrap();
                } else if path.exists() {
                    // Windows keeps the file of a program for a moment after it ended.
                    patiently(|| fs::remove_file(&path)).unwrap();
                }
                Value::Null
            }
            "age" => {
                let ago = Duration::from_secs(step["hours"].as_u64().unwrap() * 3600);
                let file = fs::File::options().write(true).open(path).unwrap();
                file.set_modified(SystemTime::now() - ago).unwrap();
                Value::Null
            }
            "online" => {
                self.online.store(flag("on"), Ordering::Relaxed);
                Value::Null
            }
            "running" => {
                IS_RUNNING.set(flag("on"));
                Value::Null
            }
            "transfer" => {
                for job in self.jobs.0.lock().unwrap().iter_mut() {
                    if job.0 == id() {
                        job.4 = text("state").to_owned();
                        if !text("url").is_empty() {
                            job.2 = text("url").to_owned();
                        }
                    }
                }
                Value::Null
            }
            "newer" => json!(kit.package(id()).is_newer()),
            "request" => json!(kit.request(&ui, &self.jobs, id()).unwrap()),
            "update" => {
                kit.update(&ui, &self.jobs, id()).unwrap();
                Value::Null
            }
            "repair" => {
                let mut settings = Settings::read(&Document::parse(""));
                settings.set("FixOwnOpti", text("fix"));
                json!(opti::repair_own(kit, &settings).unwrap().join(", "))
            }
            "frames" => json!(opti::makes_frames(&kit.opti_ini())),
            "sync" => {
                let retry = sync::run(&kit.amdnr, &kit.bin, &|| false, &|| Ok(())).unwrap();
                json!(format!("{} failed", retry.len()))
            }
            "prepare" => self.prepare(&ui, step),
            other => panic!("no step {other}"),
        };
        let said = ui.said.into_inner().unwrap();
        let mut seen = json!({ "value": value, "said": said });
        if ["request", "update", "repair", "sync", "prepare"].contains(&text("op")) {
            let jobs = self.jobs.0.lock().unwrap();
            let jobs = jobs
                .iter()
                .map(|(id, _, _, sha, state)| format!("Jaxe {} {state} {sha}", id.name()));
            seen["jobs"] = json!(jobs.collect::<Vec<_>>());
            let begin = Instant::now();
            let file = kit.amdnr.join("opened");
            while is_opened && !file.exists() && begin.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
            seen["files"] = json!(files(&kit.root));
        }
        seen
    }

    fn prepare(&self, ui: &Player, step: &Value) -> Value {
        let mut plan = plan(&step["plan"]);
        let hardware = Hardware {
            generation: match step["gen"].as_str().unwrap() {
                "RDNA4" => Gen::Rdna4,
                _ => Gen::Rdna3,
            },
            ..Hardware::default()
        };
        let start = Start {
            kit: &self.kit,
            ui,
            transfers: &self.jobs,
            hardware: &hardware,
            settings: &Settings::read(&Document::parse("")),
            engine: "jaxe.exe",
            run: run_of(step),
        };
        let result: Done = start.prepare(&mut plan);
        match result {
            Err(Stop::Cancelled) => json!("cancelled"),
            Err(Stop::Failed(lines)) => json!(format!("failed: {lines:?}")),
            Ok(()) => {
                let all = |pairs: &Pairs| -> Map<_, _> {
                    let list = pairs.iter();
                    list.map(|(k, v)| (k.to_owned(), json!(v))).collect()
                };
                let opti = plan.opti.as_ref().map(|o| {
                    json!({ "Mode": o.mode, "Count": o.count, "Upscaler": o.upscaler, "Fsr31": o.fsr31 })
                });
                json!({ "plan": {
                    "Env": all(&plan.env),
                    "Game": all(&plan.game),
                    "Summary": plan.summary,
                    "Opti": opti,
                    "AmdNr": plan.amdnr.as_ref().map(all),
                } })
            }
        }
    }
}

/// Every file of an install, a character for each byte.
fn files(root: &Path) -> BTreeMap<String, String> {
    walk(root, 20)
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let bytes = fs::read(path).unwrap();
            (name, bytes.iter().map(|b| *b as char).collect())
        })
        .collect()
}

/// Both sides' results in one form: slashes, line ends, the install's place, numbers as text, and no times.
fn alike(value: &Value, root: &str) -> Value {
    match value {
        Value::String(s) => {
            let s = s.replace("\r\n", "\n").replace('\\', "/");
            json!(s.replace(&root.replace('\\', "/"), "{root}"))
        }
        Value::Number(n) => json!(n.to_string()),
        Value::Bool(b) => json!(if *b { "True" } else { "False" }),
        Value::Array(list) => list.iter().map(|v| alike(v, root)).collect(),
        Value::Object(map) => {
            let mut map: BTreeMap<_, _> = map
                .iter()
                .map(|(k, v)| (k.replace('\\', "/"), alike(v, root)))
                .collect();
            hide_times(&mut map);
            // `jaxe.ps1` loses every letter that is not ASCII when it writes this file.
            if let Some(Value::String(ini)) = map.get_mut("bin/OptiScaler.ini") {
                *ini = ini.replace(|c: char| !c.is_ascii(), "?");
            }
            json!(map)
        }
        Value::Null => Value::Null,
    }
}

/// The list of compared files has their times, and the mark the hash of a file whose line ends differ here.
fn hide_times(files: &mut BTreeMap<String, Value>) {
    if let Some(list) = files.get_mut("amdnr/.jaxe-sync-v1") {
        let mut lines: Vec<_> = list
            .as_str()
            .unwrap()
            .lines()
            .map(|l| l.splitn(3, '|').take(2).collect::<Vec<_>>().join("|"))
            .collect();
        lines.sort();
        *list = json!(lines);
    }
}

/// What `jaxe.ps1` and this launcher make of the mark: whether its hash is that of the ini, and the rest of its line. The
/// second line is this launcher's alone.
fn check_mark(seen: &mut Value, raw: &Value, dir: &TempDir) {
    let bytes = |name: &str| -> Option<Vec<u8>> {
        let files = raw["files"].as_object()?;
        let (_, text) = files.iter().find(|(k, _)| k.replace('\\', "/") == name)?;
        Some(text.as_str().unwrap().chars().map(|c| c as u8).collect())
    };
    let (Some(ini), Some(mark)) = (bytes("bin/OptiScaler.ini"), bytes("bin/OptiScaler.jaxe"))
    else {
        return;
    };
    let hash = |content| {
        let file = dir.path().join("hash");
        fs::write(&file, content).unwrap();
        sha256(&file).unwrap()
    };
    let mark = String::from_utf8(mark).unwrap();
    let mut lines = mark.lines();
    let mark = lines.next().unwrap_or("").trim_end();
    if let Some(dll) = lines.next() {
        let name = mark.split_once('|').map_or("winmm.dll", |(_, name)| name);
        assert_eq!(dll, hash(bytes(&format!("bin/{name}")).unwrap()));
    }
    let mark = mark.replace(&hash(ini), "(the ini)");
    seen["files"]["bin/OptiScaler.jaxe"] = json!(mark);
}

fn paragraphs(value: &mut Value) {
    let Some(list) = value["said"].as_array_mut() else {
        return;
    };
    for line in list {
        let text = line.as_str().unwrap();
        let lines: Vec<_> = text.lines().filter(|l| !l.is_empty()).collect();
        // One side adds a sentence to a paragraph where the other begins a new one.
        *line = json!(lines.join(" "));
    }
}

/// Runs the cases in both launchers. Every step must say, change and leave the same.
pub fn compare(cases: &[Case]) -> BTreeMap<String, Vec<Value>> {
    let twins: Vec<_> = cases.iter().map(Twin::new).collect();
    let all: Vec<_> = twins
        .iter()
        .zip(cases)
        .map(|(twin, case)| twin.for_powershell(case))
        .collect();
    let dir = TempDir::new("twin-cases").unwrap();
    let file = dir.path().join("cases.json");
    fs::write(&file, json!(all).to_string()).unwrap();
    let out = testing::script("neural.ps1", &["-Cases", file.to_str().unwrap()]);
    let theirs: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out:.2000}"));
    check_pins(&theirs["pins"]);

    let mut results = BTreeMap::new();
    let mut wrong = vec![];
    for (twin, case) in twins.iter().zip(cases) {
        IS_RUNNING.set(false);
        let real = testing::real(twin.dir.path());
        let mut ours = vec![];
        for (i, step) in case.steps.iter().enumerate() {
            let root = twin.kit.root.display().to_string();
            let shared = place(&real.join("packages"));
            let step = step.to_string().replace("{root}", &place(&twin.kit.root));
            let step: Value = serde_json::from_str(&step.replace("{shared}", &shared)).unwrap();
            let raw = &theirs["cases"][case.name][i];
            let mut a = alike(raw, &real.join("a").display().to_string());
            check_mark(&mut a, raw, &twin.dir);
            paragraphs(&mut a);
            let mine = twin.step(&step, a["files"]["amdnr/opened"].is_string());
            let mut b = alike(&mine, &root);
            check_mark(&mut b, &mine, &twin.dir);
            paragraphs(&mut b);
            check_set(&a);
            if let Some(value) = a["value"].as_object_mut() {
                value.remove("set");
            }
            if let Some(text) = a["value"].as_str().and_then(|t| t.split_once(" known, ")) {
                a["value"] = json!(text.1);
            }
            for (at, a, b) in differences("", &a, &b) {
                wrong.push(format!(
                    "{} step {i} ({}) {at}:\n  jaxe.ps1 {a}\n  here     {b}",
                    case.name, step["op"]
                ));
            }
            ours.push(b);
        }
        check_times(&twin.kit, &real);
        results.insert(case.name.to_owned(), ours);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    results
}

/// Where two results are not the same, and what is there.
fn differences(at: &str, a: &Value, b: &Value) -> Vec<(String, String, String)> {
    if let (Value::Object(x), Value::Object(y)) = (a, b) {
        let mut names: Vec<_> = x.keys().chain(y.keys()).collect();
        names.sort();
        names.dedup();
        return names
            .into_iter()
            .flat_map(|k| differences(&format!("{at}/{k}"), &a[k], &b[k]))
            .collect();
    }
    if a == b {
        return vec![];
    }
    let (Value::String(x), Value::String(y)) = (a, b) else {
        return vec![(at.to_owned(), a.to_string(), b.to_string())];
    };
    let line = |s: &str, i| s.lines().nth(i).unwrap_or("(end)").to_owned();
    let i = (0..).find(|i| line(x, *i) != line(y, *i) || line(x, *i) == "(end)");
    let i = i.unwrap();
    vec![(format!("{at} line {i}"), line(x, i), line(y, i))]
}

/// Where both sides have a list of compared files, the pairs in it were made alike: `jaxe.ps1`'s list, with Windows'
/// slashes, is right for its own install in the eyes of this launcher too.
fn check_times(kit: &Kit, real: &Path) {
    let (amdnr, bin) = (real.join("a/amdnr"), real.join("a/bin"));
    let list = amdnr.join(sync::CACHE);
    let Ok(theirs) = fs::read_to_string(&list) else {
        return;
    };
    if !kit.amdnr.join(sync::CACHE).exists() {
        return;
    }
    let sorted = |text: &str| {
        let mut lines: Vec<_> = text.lines().map(|l| l.replace('/', "\\")).collect();
        lines.sort();
        lines
    };
    fs::remove_file(&list).unwrap();
    sync::run(&amdnr, &bin, &|| false, &|| Ok(())).unwrap();
    let ours = fs::read_to_string(&list).unwrap_or_default();
    assert_eq!(sorted(&theirs), sorted(&ours), "{}", list.display());
}

/// The addresses and hashes that are pinned here are those of `jaxe.ps1`.
fn check_pins(theirs: &Value) {
    for (name, file) in [
        ("AmdNr", PINS.suite),
        ("AmdNrMochi", PINS.mochi),
        ("AmdNrLauncher", PINS.launcher),
        ("Xess", PINS.xess),
        ("Anr", PINS.anr),
        ("NativeNr", PINS.native),
    ] {
        let theirs = ["Ver", "Url", "Sha"].map(|part| theirs[format!("{name}{part}")].as_str());
        assert_eq!(
            theirs,
            [Some(file.version), Some(file.url), Some(file.sha)],
            "{name}"
        );
    }
    assert_eq!(theirs["NativeNrDllSha"], PINS.native_dll);
    assert_eq!(theirs["NativeNrExtractorSha"], PINS.native_extractor);
    assert_eq!(theirs["AmdNrExtractorSha"], PINS.extractor);
    assert_eq!(theirs["AmdNrInputSha"], json!(PINS.inputs));
}

/// The ini of the tests has every key that `jaxe.ps1` would change, or a wrong value could go unseen.
/// One case has an empty ini on purpose.
fn check_set(theirs: &Value) {
    let Some(set) = theirs["value"]["set"].as_array() else {
        return;
    };
    let Some(ini) = theirs["files"]["bin/OptiScaler.ini"].as_str() else {
        return;
    };
    let mut section = "";
    let mut known = vec![];
    for line in ini.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
            section = name.0;
        } else if let Some((key, _)) = line.split_once('=')
            && !line.starts_with(';')
        {
            known.push(format!("{section}/{}", key.trim()).to_lowercase());
        }
    }
    for name in set.iter().filter(|_| !known.is_empty()) {
        let name = name.as_str().unwrap();
        let is_known = known.contains(&name.to_lowercase());
        assert!(is_known, "the tests' ini lacks {name}: {known:?}");
    }
}
