//! The reports beside the PowerShell launcher's own functions, through `tools/reports.ps1`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::bundle::{Bundle, Size};
use super::headline::{Session, context, headline, history, latest};
use super::logs::tail;
use super::private::{Names, Shield, secrets};
use super::relay::result_text;
use super::*;
use crate::files::TempDir;
use crate::hardware::Hardware;
use crate::testing::{self, Test};

mod bundles;
mod ends;
mod login;
mod parity;
mod relay;
mod sending;

pub const DEVICE_REMOVED: &str =
    "jaxe: host GPU failure: host GPU device removed after 5 submissions (0x887A0006)";

/// The names of a PC that is nobody's.
pub fn names() -> Names {
    Names {
        user: "ExampleTester".to_owned(),
        pc: "EXAMPLE-PC".to_owned(),
        folder: String::new(),
        domain: "EXAMPLE-DOMAIN".to_owned(),
    }
}

/// Long ago, plus these seconds.
pub fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_000_000 + seconds)
}

pub fn millis(time: Option<SystemTime>) -> Option<u64> {
    let since = time?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// A file with a time of its own.
pub fn put(test: &Test, path: &str, content: impl AsRef<[u8]>, changed: SystemTime) -> PathBuf {
    let path = test.file(path, content);
    let file = File::options().write(true).open(&path).unwrap();
    file.set_modified(changed).unwrap();
    path
}

/// An install with a title whose data is in `local/jaxe/data/ABCD`.
pub fn install(name: &str) -> Test {
    let test = testing::ctx(name);
    let config = r#"<Game><TitleId>ABCD</TitleId><Executable Name="Game.exe"/></Game>"#;
    test.file("MicrosoftGame.Config", config);
    test
}

pub fn title_data(test: &Test) -> PathBuf {
    super::title_folder(&test.ctx, &test.settings()).unwrap()
}

/// Texts from which this launcher can take more than `jaxe.ps1`: a key within a word or in the name of a field, the
/// name of the tester, more than four numbers with dots, and anything beside a letter that is not ASCII. That it never
/// takes less has a test of its own.
pub fn hides_more(text: &str) -> bool {
    static MORE: LazyLock<regex::Regex> = pattern!(concat!(
        r#"(?i)\wjxt_[a-z0-9_-]{16,}|jxt_[a-z0-9_-]{16,}["']?[ \t]*[=:]|\bTesterName|(?:\d{1,3}\.){4,}\d"#,
        r"|[^\x00-\x7f][a-z0-9]|[a-z0-9][^\x00-\x7f]",
    ));
    MORE.is_match(text)
}

/// What a zip has, in its order.
pub fn entries(zip: &Path) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let mut bytes = vec![];
            entry.read_to_end(&mut bytes).unwrap();
            (
                entry.name().to_owned(),
                String::from_utf8_lossy(&bytes).into_owned(),
            )
        })
        .collect()
}

/// A relay on this PC. It answers each request with the next of its answers, and then with nothing.
pub struct Server {
    pub address: String,
    asked: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Server {
    pub fn new(answers: Vec<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1/report", listener.local_addr().unwrap());
        let asked: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let heard = asked.clone();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut peer, request) = next_request(&listener);
                heard.lock().unwrap().push(request);
                if answer == SILENCE {
                    std::thread::sleep(Duration::from_secs(3));
                }
                let _ = peer.write_all(answer.as_bytes());
            }
        });
        Self { address, asked }
    }

    pub fn relay(&self) -> Relay {
        Relay {
            reports: self.address.clone(),
            builtin: self.address.clone(),
        }
    }

    /// The requests so far, whole.
    pub fn asked(&self) -> Vec<Vec<u8>> {
        self.asked.lock().unwrap().clone()
    }

    pub fn texts(&self) -> Vec<String> {
        let asked = self.asked();
        asked
            .iter()
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .collect()
    }
}

/// A relay that has one report whole and keeps its answer until it is told to give it.
pub struct Held {
    pub relay: Relay,
    has: std::sync::mpsc::Receiver<()>,
    go: std::sync::mpsc::Sender<()>,
}

impl Held {
    pub fn new(answer: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let reports = format!("http://{}/v1/report", listener.local_addr().unwrap());
        let ((tell, has), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let (mut peer, _) = next_request(&listener);
            tell.send(()).unwrap();
            let _ = wait.recv();
            let _ = peer.write_all(answer.as_bytes());
        });
        let builtin = reports.clone();
        let relay = Relay { reports, builtin };
        Self { relay, has, go }
    }

    /// Waits until the report is there.
    pub fn arrived(&self) {
        self.has.recv_timeout(Duration::from_secs(90)).unwrap();
    }

    pub fn answer(&self) {
        self.go.send(()).unwrap();
    }
}

/// An answer that does not come.
pub const SILENCE: &str = "silence";

pub fn answer(status: u16, body: &str) -> String {
    let length = body.len();
    format!("HTTP/1.1 {status} x\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
}

/// Waits for the launcher's next request. Other programs also look at what listens on this PC, and those do not count:
/// the launcher always says who it is.
pub fn next_request(listener: &TcpListener) -> (TcpStream, Vec<u8>) {
    loop {
        let (mut peer, _) = listener.accept().unwrap();
        let request = read_whole(&mut peer);
        if String::from_utf8_lossy(&request).contains("jaxe-launcher/") {
            return (peer, request);
        }
    }
}

fn read_whole(peer: &mut TcpStream) -> Vec<u8> {
    let mut request = vec![];
    let mut part = vec![0; 1 << 16];
    loop {
        if let Some(head) = request.windows(4).position(|end| end == b"\r\n\r\n") {
            let text = String::from_utf8_lossy(&request[..head]).to_lowercase();
            let length = text
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "));
            let length: usize = length.map_or(0, |n| n.trim().parse().unwrap());
            if request.len() >= head + 4 + length {
                return request;
            }
        }
        match peer.read(&mut part) {
            Ok(0) | Err(_) => return request,
            Ok(n) => request.extend_from_slice(&part[..n]),
        }
    }
}

/// Gives the test its own relay and browser. What a test does not name is refused.
pub fn outside(test: &Test, change: impl FnOnce(&mut Outside)) {
    let mut outside = Outside {
        relay: Relay::find(),
        ports: vec![],
        patience: Duration::from_secs(90),
        browse: Box::new(|page| panic!("nobody asked for {page}")),
        pause: Duration::from_millis(5),
    };
    change(&mut outside);
    assert!(test.reports.outside.set(Arc::new(outside)).is_ok());
}

pub fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(90), "no {what}");
        std::thread::sleep(Duration::from_millis(3));
    }
}

/// Everything the window was told, as one text.
pub fn all_told(test: &Test) -> String {
    let told: Vec<_> = test
        .events()
        .iter()
        .map(|(_, value)| value.to_string())
        .collect();
    told.join("\n")
}

/// How the newest job of this name ended: `done`, `failed` or `cancelled`, and its texts in English.
pub fn ended(test: &Test, name: &str) -> (String, Vec<String>) {
    let find = || {
        let ends = |event: &Value| event["type"] == "ended" && event["name"] == name;
        let events = test.events();
        events.into_iter().map(|(_, event)| event).rfind(ends)
    };
    until("end of the job", || find().is_some());
    let event = find().unwrap();
    let lines = event["lines"].as_array().unwrap().iter();
    let text = Some(&event["text"]).filter(|text| text.is_object());
    let outcome = event["outcome"].as_str().unwrap().to_owned();
    (outcome, lines.chain(text).map(english).collect())
}

/// A text as the window got it.
pub fn english(value: &Value) -> String {
    text_of(value).english()
}

fn text_of(value: &Value) -> Text {
    let arg = |arg: &Value| match arg.as_str() {
        Some(plain) => plain.into(),
        None => text_of(arg).into(),
    };
    Text {
        key: value["key"].as_str().unwrap().to_owned(),
        args: value["args"].as_array().unwrap().iter().map(arg).collect(),
    }
}

pub fn session_json(session: &Session) -> Value {
    json!({
        "path": session.path,
        "started": millis(session.started),
        "before": millis(session.before),
        "process": session.process,
    })
}

pub struct Paths {
    pub root: PathBuf,
    pub data: PathBuf,
    pub temp: PathBuf,
}

pub fn paths(test: &Test) -> Paths {
    let temp = test.dir().join("temp");
    fs::create_dir_all(&temp).unwrap();
    Paths {
        root: test.install.root.clone(),
        data: title_data(test).parent().unwrap().to_owned(),
        temp,
    }
}

pub fn answers(cases: &Value) -> Value {
    let dir = TempDir::new("reports-parity").unwrap();
    let (input, output) = (
        dir.path().join("cases.json"),
        dir.path().join("results.json"),
    );
    fs::write(&input, cases.to_string()).unwrap();
    testing::script(
        "reports.ps1",
        &[
            "-Cases",
            input.to_str().unwrap(),
            "-Out",
            output.to_str().unwrap(),
        ],
    );
    serde_json::from_slice(&fs::read(output).unwrap()).unwrap()
}

/// Numbers that look random and are the same every time.
pub struct Dice(pub u64);

impl Dice {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }

    pub fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

pub fn record(time: u64, process: u32, line: &str) -> String {
    format!("unix time {time}, process {process}\r\n{line}\r\nstack\r\n")
}

pub fn session(started: Option<u64>, before: Option<u64>, process: Option<u32>) -> Session {
    Session {
        path: None,
        started: started.map(at),
        before: before.map(at),
        process,
    }
}

pub fn cases(names: &Names) -> Value {
    json!({
        "user": names.user, "pc": names.pc, "domain": names.domain,
        "hardware": { "Cpu": "Host CPU", "Gpu": "Host GPU", "RamGB": 64, "VramGB": 24 },
    })
}

pub fn texts(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}

/// The name of the player's folder, which PowerShell reads from the system.
pub fn folder() -> String {
    std::env::home_dir()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

pub fn start(text: &str) -> String {
    text.chars().take(1500).collect()
}
