//! The launcher as an MCP server: the real program with pipes, as an assistant's client starts it, on a made-up install.
//! Everything it says is searched for the names and keys that were planted there.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[cfg(windows)]
#[path = "../src/process/stand_in.rs"]
mod stand_in;

/// Longer than any answer takes that is not told to be slow.
const SOON: Duration = Duration::from_secs(60);
/// In everything private, in some case.
const PLANTED: &str = "planted";
const TESTER_KEY: &str = "jxt_PLANTED0123456789abcdef";
const LEVELS: [&str; 3] = ["Read", "Settings", "Play"];
const READ_ONLY: [&str; 8] = [
    "status",
    "list_settings",
    "get_setting",
    "preview_launch",
    "hardware",
    "fixes",
    "mods",
    "read_log",
];

/// The part of the DirectX files that has their version, the one the engine runs with.
fn directx() -> Vec<u8> {
    let pins: Value = serde_json::from_str(include_str!("../../schema/addons.json")).unwrap();
    let version = format!("{}.0", pins["agility"]["version"].as_str().unwrap());
    let units = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let mut all = vec![0, version.len() as u16 + 1, 1];
    all.extend(units("FileVersion"));
    // To the next multiple of four bytes.
    all.push(0);
    all.extend(units(&version));
    all.into_iter().flat_map(u16::to_le_bytes).collect()
}

/// An install in the folder of a player whose names must not come out.
struct Install {
    dir: PathBuf,
}

impl Install {
    /// `engine`: the shell script that stands in for the engine, or the steps of the stand-in on Windows.
    fn new(name: &str, engine: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("jaxe-mcp-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let install = Self {
            dir: dir.join("PlantedHome"),
        };
        let game = install.dir.join("game");
        install.put("game/Game.exe", "game");
        install.put(
            "game/MicrosoftGame.Config",
            r#"<Game><Executable Name="Game.exe"/><TitleId>AB12</TitleId></Game>"#,
        );
        install.put("jaxe/jaxe.ps1", "");
        install.put("jaxe/version.txt", "2026.12.24.1");
        let ini = [
            "Theme=Red".to_owned(),
            format!("GameDir={}", game.display()),
            format!("TesterKey={TESTER_KEY}"),
            "TesterName=Planted Tester".to_owned(),
            // Nothing that has to be downloaded.
            "ModMenu=Off".to_owned(),
            "Mods=Off".to_owned(),
            format!("Extra=JAXE_VSYNC=1;JAXE_DATA_DIR={}", install.dir.display()),
        ];
        install.put("jaxe/jaxe.ini", ini.join("\r\n") + "\r\n");
        let log = format!(
            "start {}\nPlantedUser on PLANTED-PC as Planted Tester, 203.0.113.7\nTesterKey={TESTER_KEY}\n\
             see https://example.com/?k={TESTER_KEY}\nthe end\n",
            game.display()
        );
        install.put("jaxe/logs/run-20261224-101010-000.log.err", log);
        // The DirectX files, or on Windows a box says that they are missing.
        for file in ["D3D12Core.dll", "d3d12SDKLayers.dll"] {
            install.put(&format!("jaxe/bin/D3D12/{file}"), directx());
        }
        let program = install.dir.join("jaxe/bin/jaxe.exe");
        #[cfg(unix)]
        jaxe_launcher::testing::program(&program, engine);
        #[cfg(windows)]
        stand_in::put(&program, engine);
        install
    }

    fn put(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn ini(&self) -> String {
        fs::read_to_string(self.dir.join("jaxe/jaxe.ini")).unwrap()
    }

    /// The program with only the variables it is told.
    fn program(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_jaxe-launcher"));
        command.env_clear();
        for name in ["PATH", "TMPDIR", "TEMP", "TMP", "SystemRoot", "SystemDrive"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("JAXE_LAUNCHER_ROOT", self.dir.join("jaxe"))
            .env("LOCALAPPDATA", self.dir.join("jaxe/LocalAppData"))
            .env("HOME", &self.dir)
            .env("USERPROFILE", &self.dir)
            .env("USERNAME", "PlantedUser")
            .env("COMPUTERNAME", "PLANTED-PC")
            // Nobody listens there, so a test that wants something from the network does not get it.
            .env("ALL_PROXY", "http://127.0.0.1:9");
        command
    }

    fn server(&self, level: &str) -> Server {
        let mut command = self.program();
        command.args(["-Mcp", level]);
        Server::start(command)
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.dir.parent().unwrap());
    }
}

struct Server {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    /// Messages that came while another was waited for.
    early: Vec<Value>,
    /// Everything it said.
    said: String,
    next: i64,
}

impl Server {
    fn start(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (told, lines) = channel();
        let output = BufReader::new(child.stdout.take().unwrap());
        thread::spawn(move || {
            for line in output.lines() {
                let _ = told.send(line.unwrap());
            }
        });
        Self {
            input: child.stdin.take(),
            child,
            lines,
            early: vec![],
            said: String::new(),
            next: 1,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(bytes).unwrap();
        input.flush().unwrap();
    }

    fn send(&mut self, message: &Value) {
        self.write(format!("{message}\n").as_bytes());
    }

    /// `None` when the output has ended, which it only does when no other program has it.
    fn receive(&mut self) -> Option<Value> {
        let line = match self.lines.recv_timeout(SOON) {
            Ok(line) => line,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => panic!("no answer, and no end of the output"),
        };
        self.said += &line;
        self.said += "\n";
        Some(serde_json::from_str(&line).unwrap())
    }

    /// The next message, which has to be there soon.
    fn hear(&mut self) -> Value {
        self.receive().expect("an answer")
    }

    /// The answer to the request with this id. Others can come before it.
    fn answer(&mut self, id: i64) -> Value {
        if let Some(at) = self.early.iter().position(|message| message["id"] == id) {
            return self.early.remove(at);
        }
        loop {
            let message = self.hear();
            if message["id"] == id {
                return message;
            }
            self.early.push(message);
        }
    }

    /// Sends a request of the version without sessions and returns its id.
    fn request(&mut self, method: &str, mut params: Value) -> i64 {
        self.next += 1;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        let id = self.next;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.request(method, params);
        self.answer(id)
    }

    /// A tool's text, or why it did not do it.
    fn call(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let answer = self.ask(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let result = &answer["result"];
        assert_eq!(result["resultType"], "complete", "{answer}");
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if let Some(data) = result.get("structuredContent") {
            assert_eq!(&serde_json::from_str::<Value>(&text).unwrap(), data);
        }
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }

    fn data(&mut self, name: &str, arguments: Value) -> Value {
        serde_json::from_str(&self.call(name, arguments).unwrap()).unwrap()
    }

    fn wait(&mut self, limit: Duration) -> Option<i32> {
        let since = Instant::now();
        while since.elapsed() < limit {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        panic!("the server did not end");
    }

    /// Ends the input. Returns the messages that came after it.
    fn end(mut self) -> Vec<Value> {
        drop(self.input.take());
        assert_eq!(self.wait(Duration::from_secs(10)), Some(0));
        let mut last = vec![];
        while let Some(message) = self.receive() {
            last.push(message);
        }
        let mut errors = String::new();
        let mut stream = self.child.stderr.take().unwrap();
        stream.read_to_string(&mut errors).unwrap();
        assert_eq!(errors, "");
        let said = self.said.to_lowercase();
        if let Some(at) = said.find(PLANTED) {
            panic!(
                "a private word came out: {}",
                &self.said[at.saturating_sub(200)..at + 40]
            );
        }
        last
    }
}

fn names(answer: &Value) -> Vec<&str> {
    let tools = answer["result"]["tools"].as_array().unwrap();
    tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

#[test]
fn a_client_without_sessions_is_served_from_start_to_end() {
    let install = Install::new("modern", "exit 1");
    let mut server = install.server("Read");
    let discovered = server.ask("server/discover", json!({}));
    let result = &discovered["result"];
    assert_eq!(result["supportedVersions"], json!(["2026-07-28"]));
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "jaxe"
    );
    let list = server.ask("tools/list", json!({}));
    assert_eq!(names(&list), READ_ONLY);
    assert_eq!(list["result"]["cacheScope"], "private");
    assert!(list["result"]["ttlMs"].is_u64());
    let status = server.data("status", json!({}));
    assert_eq!(status["jaxe"], "2026.12.24.1");
    assert_eq!(status["game"], "Game.exe");
    assert_eq!(
        (&status["running"], &status["can_start"]),
        (&json!(false), &json!(true))
    );

    let unknown = server.ask("tools/call", json!({ "name": "rm" }));
    assert_eq!(unknown["error"]["code"], -32602);
    let subscription = server.request("subscriptions/listen", json!({ "notifications": {} }));
    let confirmed = server.hear();
    assert_eq!(
        confirmed["method"],
        "notifications/subscriptions/acknowledged"
    );
    let last = server.end();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0]["id"], subscription);
}

#[test]
fn a_client_with_a_session_is_served_from_start_to_end() {
    let install = Install::new("sessions", "exit 1");
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let mut server = install.server("Read");
        let params = json!({
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        });
        let ask = |server: &mut Server, id: i64, method: &str, params: Value| {
            server.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
            server.answer(id)
        };
        let begun = ask(&mut server, 0, "initialize", params);
        assert_eq!(begun["result"]["protocolVersion"], version);
        assert_eq!(begun["result"]["serverInfo"]["name"], "jaxe");
        server.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        assert_eq!(ask(&mut server, 1, "ping", json!({}))["result"], json!({}));
        let list = ask(&mut server, 2, "tools/list", json!({}));
        assert_eq!(names(&list), READ_ONLY);
        let result = list["result"].as_object().unwrap();
        assert_eq!(
            result.keys().collect::<Vec<_>>(),
            ["tools"],
            "nothing newer"
        );
        let setting = json!({ "name": "get_setting", "arguments": { "key": "Upscaler" } });
        let called = ask(&mut server, 3, "tools/call", setting);
        let text = called["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(r#""default":"Profile""#), "{text}");
        let is_new = version >= "2025-06-18";
        assert_eq!(called["result"].get("structuredContent").is_some(), is_new);
        assert!(server.end().is_empty());
    }
}

#[test]
fn every_tool_answers_at_its_level_and_is_refused_below_it() {
    // At Play level stop_game would also stop a different test's stand-in.
    let _alone = with_an_engine::alone();
    let probe = r#"[ "$1" = gpu-probe ] && printf 'JAXE_DXGI\tdiscrete\t1002:7550\t16311\tyes\tAMD Radeon RX 9070 XT\nJAXE_VK\tdiscrete\t1.4.309\tAMD 25.9.1\nJAXE_GPU\tfull\t16368\t16311\tyes\tAMD Radeon RX 9070 XT\n'"#;
    let install = Install::new("levels", probe);
    let before = install.ini();
    let change = json!({ "changes": [{ "key": "FrameRate", "value": "60" }] });
    for (at, level) in LEVELS.into_iter().enumerate() {
        let mut server = install.server(level);
        for name in READ_ONLY {
            let arguments = match name {
                "get_setting" => json!({ "key": "Extra" }),
                _ => json!({}),
            };
            let text = server.call(name, arguments).unwrap();
            let has = match name {
                "status" => level,
                "list_settings" => r#""key":"FrameRate""#,
                "get_setting" => "JAXE_VSYNC=1;JAXE_DATA_DIR=<redacted>",
                "preview_launch" => "[advanced] JAXE_VSYNC=1",
                "hardware" if cfg!(unix) => "ReBAR: Full access",
                "fixes" => "CrashFix",
                "mods" => "ModMenu",
                "read_log" => "\nthe end",
                _ => "",
            };
            assert!(text.contains(has), "{name}: {text}");
        }
        for name in READ_ONLY {
            let why = server.call(name, json!({ "path": "C:\\" })).unwrap_err();
            assert!(why.contains("has no argument `path`"), "{why}");
        }
        assert_eq!(install.ini(), before);

        let mut may = |name: &str, arguments: &Value, needs: usize| {
            let answer = server.call(name, arguments.clone());
            let refused = answer
                .as_ref()
                .is_err_and(|why| why.contains("not allowed here"));
            assert_eq!(refused, at < needs, "{name} at {level}: {answer:?}");
            answer
        };
        let _ = may("change_settings", &change, 1);
        let changed = install.ini() != before;
        assert_eq!(changed, at >= 1);
        let _ = may("reset_settings", &json!({ "keys": ["FrameRate"] }), 1);
        with_an_engine::wait_for_no_game();
        let stopped = may("stop_game", &json!({}), 2);
        assert!(stopped.is_err(), "it does not run");
        if at < 2 {
            let _ = may("start_game", &json!({}), 2);
        }
        server.end();
        fs::write(install.dir.join("jaxe/jaxe.ini"), &before).unwrap();
    }
}

#[test]
fn whatever_arrives_the_server_goes_on() {
    let install = Install::new("hostile", "exit 1");
    let mut server = install.server("Play");
    let deep = "[".repeat(200_000);
    let long = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{}\"}}",
        "x".repeat(3 << 20)
    );
    let hostile: [&[u8]; 14] = [
        b"Content-Length: 20\r\n",
        b"\0\0\0",
        b"\xff\xfe\xfd",
        b"null",
        b"[]",
        b"{}",
        b"\"text\"",
        b"[[[[]]]]",
        deep.as_bytes(),
        long.as_bytes(),
        br#"{"jsonrpc":"2.0","id":"\ud800","method":"ping"}"#,
        br#"{"jsonrpc":"2.0","id":[1],"method":"tools/call"}"#,
        br#"{"jsonrpc":"2.0","id":1e999,"method":"ping"}"#,
        br#"{"jsonrpc":"2.0","method":7}"#,
    ];
    for bytes in hostile {
        server.write(bytes);
        server.write(b"\n");
        let answer = server.hear();
        assert!(
            answer["error"]["code"].as_i64().unwrap() <= -32600,
            "{answer}"
        );
    }
    for (method, params) in [
        ("tools/call", json!({ "name": { "a": 1 } })),
        (
            "tools/call",
            json!({ "name": "get_setting", "arguments": "x" }),
        ),
        ("initialize", json!({ "protocolVersion": [] })),
        ("../../etc", json!({})),
        ("", json!({})),
    ] {
        let answer = server.ask(method, params);
        assert!(
            answer["error"]["code"].as_i64().unwrap() <= -32600,
            "{answer}"
        );
    }
    let odd = "\u{202e}\0\r\n;=<redacted>".repeat(300);
    for (name, arguments) in [
        ("get_setting", json!({ "key": odd })),
        ("get_setting", json!({ "key": null })),
        ("list_settings", json!({ "page": odd })),
        (
            "change_settings",
            json!({ "changes": { "FrameRate": "60" } }),
        ),
        (
            "change_settings",
            json!({ "changes": [{ "key": "Extra", "value": odd }] }),
        ),
        (
            "change_settings",
            json!({ "changes": [{ "key": "FrameRate", "value": odd }] }),
        ),
        (
            "change_settings",
            json!({ "changes": [{ "key": "GameDir", "value": "C:\\" }] }),
        ),
        ("reset_settings", json!({ "keys": [1] })),
        ("read_log", json!({ "lines": 1e30 })),
        ("read_log", json!({ "skip": "../jaxe.ini" })),
    ] {
        let why = server.call(name, arguments).unwrap_err();
        assert!(why.len() < 1200 && !why.contains('\0'), "{why}");
    }
    // Lines in pieces, and many at once.
    server.write(b"{\"jsonrpc\":\"2.0\",");
    thread::sleep(Duration::from_millis(50));
    server.write(b"\"id\":900,\"method\":\"ping\"}\r\n");
    assert_eq!(server.answer(900)["result"], json!({}));
    let many: String = (1000..1500)
        .map(|id| json!({ "jsonrpc": "2.0", "id": id, "method": "ping" }).to_string() + "\n")
        .collect();
    server.write(many.as_bytes());
    for id in 1000..1500 {
        assert_eq!(server.hear()["id"], id);
    }
    assert!(server.call("status", json!({})).is_ok());
    server.end();
}

#[test]
fn a_wrong_level_ends_with_code_2_and_says_nothing_on_the_output() {
    let install = Install::new("wrong-level", "exit 1");
    for words in [
        &["-Mcp"][..],
        &["-Mcp", "Everything"],
        &["-Mcp", "Play", "-NoGui"],
        &["-NoGui", "-Mcp", "Play"],
    ] {
        let output = install
            .program()
            .args(words)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{words:?}");
        assert!(output.stdout.is_empty());
        let why = String::from_utf8(output.stderr).unwrap();
        assert!(
            why.contains("-Mcp Settings") && why.lines().count() == 1,
            "{why}"
        );
    }
}

#[test]
fn without_an_install_every_tool_says_so() {
    let install = Install::new("no-install", "exit 1");
    fs::remove_file(install.dir.join("jaxe/jaxe.ps1")).unwrap();
    let mut server = install.server("Play");
    for name in ["status", "change_settings", "start_game"] {
        let why = server.call(name, json!({})).unwrap_err();
        assert!(why.starts_with("No jaxe install found"), "{why}");
    }
    server.end();
}

/// One at a time: on Windows each sees the engines of all installs.
mod with_an_engine {
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use super::*;

    pub(super) fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the stand-in does, for a shell and for the one on Windows.
    fn does(script: &'static str, steps: &'static str) -> &'static str {
        if cfg!(windows) { steps } else { script }
    }

    /// Whether this stand-in runs.
    #[cfg(unix)]
    fn runs(engine: &Path) -> bool {
        let output = Command::new("ps")
            .args(["-axww", "-o", "stat=,args="])
            .output();
        let list = String::from_utf8_lossy(&output.unwrap().stdout).into_owned();
        let engine = engine.to_str().unwrap();
        list.lines()
            .any(|line| line.contains(engine) && !line.trim_start().starts_with('Z'))
    }

    /// Windows lets nobody write to a program that runs. Not while it may be about to start: this look would prevent that.
    #[cfg(windows)]
    fn runs(engine: &Path) -> bool {
        fs::OpenOptions::new().write(true).open(engine).is_err()
    }

    /// How many engines run on this PC. The launcher finds them by their name, and `stop_game` ends each that runs a game:
    /// a player's too, so the test only goes on when there is none but its own.
    fn engines() -> usize {
        if !cfg!(windows) {
            return 0;
        }
        let output = Command::new("tasklist")
            .args(["/nh", "/fo", "csv"])
            .output();
        let list = String::from_utf8_lossy(&output.unwrap().stdout).to_lowercase();
        let is_one = |line: &&str| {
            line.starts_with("\"jaxe.exe\"") || line.starts_with("\"jaxe-rx6000.exe\"")
        };
        list.lines().filter(is_one).count()
    }

    fn wait_for(what: &str, is_so: impl Fn() -> bool) {
        let since = Instant::now();
        while !is_so() {
            assert!(since.elapsed() < SOON, "{what}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub(super) fn wait_for_no_game() {
        wait_for("no other game runs on this PC", || engines() == 0);
    }

    #[test]
    fn a_ping_and_a_cancellation_do_not_wait_for_a_slow_tool() {
        let _alone = alone();
        let install = Install::new("slow", does("exec sleep 47", "sleep 47000"));
        let mut server = install.server("Read");
        let engine = install.dir.join("jaxe/bin/jaxe.exe");
        let slow = server.request("tools/call", json!({ "name": "hardware" }));
        let since = Instant::now();
        server.send(&json!({ "jsonrpc": "2.0", "id": 900, "method": "ping" }));
        assert_eq!(server.hear()["id"], 900);
        assert!(
            server.call("list_settings", json!({})).is_ok(),
            "another thread"
        );
        let params = json!({ "requestId": slow, "reason": "enough" });
        server.send(
            &json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params }),
        );
        server.send(&json!({ "jsonrpc": "2.0", "id": 901, "method": "ping" }));
        assert_eq!(server.hear()["id"], 901);

        // The end does not wait for the check either, and takes it along.
        let slow = server.request("tools/call", json!({ "name": "hardware" }));
        let last = server.end();
        assert!(last.iter().all(|message| message["id"] != slow), "{last:?}");
        assert!(since.elapsed() < Duration::from_secs(30));
        wait_for("the check ends", || !runs(&engine));
    }

    #[test]
    fn the_game_outlives_the_server_has_none_of_its_pipes_and_can_be_stopped() {
        // Says whether it has a pipe, and goes on.
        let engine = r#"case "$1" in
            run) : > "$(dirname "$0")/../started"
                 for n in 0 1 2; do [ -p /dev/fd/$n ] && echo "$n" >> "$(dirname "$0")/../pipes"; done
                 while :; do sleep 1; done;;
        esac"#;
        let steps = "run: write ../started\nrun: pipes ../pipes\nrun: sleep 120000";
        let _alone = alone();
        let install = Install::new("play", does(engine, steps));
        let root = install.dir.join("jaxe");
        let game = root.join("bin/jaxe.exe");
        wait_for_no_game();
        let mut server = install.server("Play");
        let started = server.data("start_game", json!({}));
        assert_eq!(started["state"], "running", "{started}");
        // "running" says that it began, not how far it is.
        wait_for("the game writes its file", || {
            root.join("started").is_file()
        });
        let status = server.data("status", json!({}));
        assert_eq!(
            (&status["running"], &status["starting"]),
            (&json!(true), &json!(false))
        );
        let again = server.call("start_game", json!({})).unwrap_err();
        assert!(again.contains("runs already"), "{again}");
        // Its output ends too, although the game goes on.
        server.end();
        thread::sleep(Duration::from_millis(500));
        assert!(runs(&game), "it goes on");
        assert!(
            !root.join("pipes").exists(),
            "it has none of the server's pipes"
        );

        let mut other = install.server("Play");
        assert_eq!(other.data("status", json!({}))["running"], true);
        assert!(engines() <= 1, "another game was started meanwhile");
        assert_eq!(other.data("stop_game", json!({}))["state"], "stopped");
        assert!(!runs(&game));
        assert!(other.call("stop_game", json!({})).is_err());
        other.end();
    }

    #[test]
    fn a_start_that_is_cancelled_before_it_began_never_begins() {
        // It waits for the check of the graphics card, which runs the engine too.
        let engine = r#"case "$1" in
            run) : > "$(dirname "$0")/../started";;
            *) : > "$(dirname "$0")/../checking"; sleep 2;;
        esac"#;
        let steps = "run: write ../started\ngpu-probe: write ../checking\ngpu-probe: sleep 2000";
        let _alone = alone();
        let install = Install::new("cancelled", does(engine, steps));
        let root = install.dir.join("jaxe");
        let mut server = install.server("Play");
        let check = server.request("tools/call", json!({ "name": "hardware" }));
        wait_for("the check", || root.join("checking").is_file());
        let start = server.request("tools/call", json!({ "name": "start_game" }));
        thread::sleep(Duration::from_millis(500));
        let params = json!({ "requestId": start });
        server.send(
            &json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params }),
        );
        assert_eq!(server.hear()["id"], check);
        thread::sleep(Duration::from_secs(2));
        assert_eq!(server.data("status", json!({}))["starting"], false);
        server.end();
        assert!(!root.join("started").exists());
    }

    #[test]
    fn a_start_that_cannot_be_says_what_is_missing() {
        let _alone = alone();
        wait_for_no_game();
        let install = Install::new("missing", "exit 1");
        fs::remove_file(install.dir.join("game/Game.exe")).unwrap();
        let mut server = install.server("Play");
        let why = server.call("start_game", json!({})).unwrap_err();
        assert!(why.contains("Pick the game folder first"), "{why}");
        fs::remove_file(install.dir.join("jaxe/bin/jaxe.exe")).unwrap();
        let status = server.data("status", json!({}));
        assert_eq!(status["can_start"], false);
        assert_eq!(status["missing"].as_array().unwrap().len(), 2);
        server.end();
    }
}
