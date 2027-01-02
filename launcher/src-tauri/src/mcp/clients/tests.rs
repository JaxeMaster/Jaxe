use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::files::TempDir;
use crate::testing;
use crate::ui::{Console, Pick, Question};

/// Answers every question with this button, and remembers what it was asked.
struct Answers(Option<usize>, Mutex<Vec<String>>);

impl Ui for Answers {
    fn step(&self, _: Text, _: Option<f64>) {}
    fn ask(&self, question: Question) -> Option<usize> {
        self.1.lock().unwrap().push(question.lines[0].key.clone());
        self.0
    }
    fn toast(&self, _: &'static str, _: Text) {}
    fn pick(&self, _: Pick) -> Option<PathBuf> {
        None
    }
    fn cancelled(&self) -> bool {
        false
    }
}

fn answers(button: Option<usize>) -> Answers {
    Answers(button, Mutex::default())
}

/// A folder with spaces, an umlaut and all that a command line would trip over.
const PROGRAM: &str = r#"C:\Users\Jörg "JD" O'Neil\Games & Co\100% ^jaxe!\jaxe-launcher.exe"#;

fn server(level: Level) -> Server {
    Server::new(PROGRAM, level)
}

const CLAUDE: &str = r#"{
  "numStartups": 12,
  "big": 12345678901234567890123,
  "ratio": 1.0,
  "tip": "caf\u00e9 \/ \ud83d",
  "mcpServers": {
    "other": {
      "type": "stdio",
      "command": "npx",
      "args": [
        "-y",
        "x"
      ],
      "env": {
        "KEY": "secret"
      }
    }
  },
  "projects": {
    "C:/work": {
      "mcpServers": {},
      "history": []
    }
  }
}"#;

const CODEX: &str = r#"# My settings
model = "gpt-5"   # the good one
instructions = """
Be short.
"""

[mcp_servers.other] # from a friend
command = "npx"
args = [ "-y", "x" ]

# Folders
[projects.'C:\work']
trust_level = "trusted"
# the end
"#;

/// Files as they are found, by client.
fn files() -> Vec<(Client, String)> {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let mut all = vec![];
    for text in [
        CLAUDE,
        "{}",
        "{}\n",
        r#"{"a":1,"mcpServers":{"other":{"url":"https://x"}}}"#,
        r#"{"a":1}"#,
        "{\n\t\"a\": {\n\t\t\"b\": 1\n\t}\n}\n",
        "  {\n    \"mcpServers\": {\n        \"z\": {}\n    }\n}\n\n",
    ] {
        all.extend([text.to_owned(), crlf(text)].map(|text| (Client::Claude, text)));
    }
    for text in [
        CODEX,
        "",
        "# only a remark\n",
        "model = \"x\"",
        "model = \"x\"\n\n\n",
        "[mcp_servers]\n\n[z]\na = 1\n",
        "[mcp_servers]\nother = { command = \"a\" }\n[z]\na = 1\n",
        "mcp_servers = { other = { command = \"npx\" } }\nm = 1\n",
        "mcp_servers.other.command = \"npx\"\nm = 1\n",
        "[[hooks]]\na = 1\n[[hooks]]\na = 2",
        "tui.x = 1\nmodel = 1\ntui.y = 2\n[ mcp_servers . z ] \n  command = \"a\"\n# args = []\n",
        "a = 1\r\nb = 2\nc = \"\"\"x\ny\r\n\"\"\"\n[d]\r\n",
    ] {
        all.extend([text.to_owned(), crlf(&text.replace('\r', ""))].map(|t| (Client::Codex, t)));
    }
    all
}

#[test]
fn adding_updating_and_removing_gives_the_text_back_byte_for_byte() {
    for (client, text) in files() {
        assert_eq!(client.find(&text).map(|s| s.is_some()), Ok(false), "{text}");
        let added = client.put(&text, &server(Level::Settings)).unwrap();
        let found = client.find(&added);
        assert_eq!(found, Ok(Some(server(Level::Settings))), "{added:?}");
        let updated = client.put(&added, &server(Level::Play)).unwrap();
        assert_eq!(updated, added.replace("Settings", "Play"), "{text}");
        assert_eq!(client.cut(&updated).as_ref(), Ok(&text), "{updated:?}");
        // Line ends are those of the file.
        if text.contains("\r\n") && !text.replace("\r\n", "").contains('\n') {
            assert!(!added.replace("\r\n", "").contains('\n'), "{added:?}");
        }
    }
}

#[test]
fn the_entries_are_what_the_assistants_write_themselves() {
    let server = Server::new(r"C:\Games\jaxe\jaxe-launcher.exe", Level::Settings);
    let entry = r#"    "jaxe": {
      "type": "stdio",
      "command": "C:\\Games\\jaxe\\jaxe-launcher.exe",
      "args": [
        "-Mcp",
        "Settings"
      ],
      "env": {}
    }
  }"#;
    let empty = json::put("{\n  \"a\": 1\n}", &server).unwrap();
    let expected = format!("{{\n  \"a\": 1,\n  \"mcpServers\": {{\n{entry}\n}}");
    assert_eq!(empty, expected);
    let full = json::put(CLAUDE, &server).unwrap();
    let expected = CLAUDE.replacen("    }\n  },", &format!("    }},\n{entry},"), 1);
    assert_eq!(full, expected);

    let entry = r#"[mcp_servers.jaxe]
command = 'C:\Games\jaxe\jaxe-launcher.exe'
args = ["-Mcp", "Settings"]
"#;
    assert_eq!(toml::put("", &server).unwrap(), entry);
    let full = toml::put(CODEX, &server).unwrap();
    assert_eq!(full, format!("{CODEX}\n{entry}"));
}

#[test]
fn an_update_keeps_what_the_player_added_to_the_entry() {
    let text = r#"{"mcpServers":{"jaxe":{"timeout":5000,"command":"old","args":["-mcp","read"],"env":{"A":"b"}},"z":{}}}"#;
    let after = json::put(text, &Server::new("new", Level::Play)).unwrap();
    let expected = text.replace("old", "new");
    assert_eq!(
        after,
        expected.replace(r#""-mcp","read""#, r#""-Mcp","Play""#)
    );

    let text = "[mcp_servers.jaxe]\nenabled = false\ncommand = \"old\" # mine\nargs = [\"-Mcp\", \"Read\"]\n\n[mcp_servers.jaxe.tools.status]\napproval_mode = \"approve\"\n";
    let after = toml::put(text, &Server::new("new", Level::Play)).unwrap();
    assert_eq!(after, text.replace("old", "new").replace("Read", "Play"));
    assert_eq!(toml::cut(&after).unwrap(), "");
}

#[test]
fn an_entry_goes_whichever_way_it_is_written_and_nothing_else_does() {
    let list = "args = [\n  \"-Mcp\", # mine\n  \"Read\",\n]\n";
    let own_table =
        format!("\n[mcp_servers.jaxe.env]\nA = 1\n\n[mcp_servers.jaxe]\ncommand = \"x\"\n{list}");
    // What is before the entry, the entry, and what is after it.
    for (before, entry, after) in [
        (
            "tui.x = 1\nb = 1\ntui.y = 2\n",
            own_table.as_str(),
            "# args = []\n\n[mcp_servers.z]\n",
        ),
        (
            "[mcp_servers]\n",
            "jaxe.command = \"x\"\njaxe.args = [\"-Mcp\"] # mine\n",
            "z.command = \"npx\"\n",
        ),
        (
            "mcp_servers.jaxe2.command = \"npx\"\n",
            "mcp_servers.jaxe = { command = \"x\", args = [\"-Mcp\"] }\n",
            "a = '''\n[mcp_servers.jaxe]\n'''\n",
        ),
        (
            "mcp_servers = { ",
            "jaxe = { command = \"x\", args = [\"-Mcp\"] }, ",
            "z = { command = \"npx\" } }\n",
        ),
        (
            "mcp_servers = { z = { command = \"npx\" }",
            ", jaxe = { command = \"x\", args = [\"-Mcp\"] }",
            " }\n",
        ),
        (
            "[mcp_servers.z]\n",
            "\n[[mcp_servers.jaxe]]\na = 1\n\n[[mcp_servers.jaxe]]\n",
            "\n[y]\n",
        ),
    ] {
        let all = [before, entry, after].concat();
        let without = [before, after].concat();
        assert_eq!(toml::cut(&all).as_ref(), Ok(&without), "{all}");
        let windows = |text: &str| text.replace('\n', "\r\n");
        assert_eq!(toml::cut(&windows(&all)), Ok(windows(&without)), "{all}");
        let put = toml::put(&all, &server(Level::Play)).unwrap();
        assert_eq!(toml::find(&put), Ok(Some(server(Level::Play))), "{put}");
        assert_eq!(toml::cut(&put), Ok(without), "{put}");
    }
}

#[test]
fn a_file_with_a_mistake_is_never_changed() {
    let claude = [
        "",
        " \n",
        "[]",
        "{\"a\": }",
        "{\n  // remark\n  \"a\": 1\n}",
        "{\"mcpServers\": []}",
        "{\"mcpServers\": {\"jaxe\": {}}",
    ];
    let codex = ["model = ", "a = 1\na = 2\n", "mcp_servers = 1\n", "[x\n"];
    let all = claude.map(|text| (Client::Claude, text)).into_iter();
    for (client, text) in all.chain(codex.map(|text| (Client::Codex, text))) {
        assert_eq!(client.find(text), Err(Broken), "{text}");
        assert_eq!(client.put(text, &server(Level::Read)), Err(Broken));
        assert_eq!(client.cut(text), Err(Broken), "{text}");
        let home = Home::new();
        let file = home.write(client, text);
        let error = put(&home.places, &Console, client, &server(Level::Read));
        assert_eq!(key(error), "mcp.broken");
        assert_eq!(key(cut(&home.places, &Console, client)), "mcp.broken");
        assert_eq!(home.look(client).state, State::Unreadable);
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
}

/// A home with both assistants' files.
struct Home {
    dir: TempDir,
    places: Places,
}

impl Home {
    fn new() -> Self {
        let dir = TempDir::new("mcp").unwrap();
        let places = Places::at(dir.path().to_owned());
        Self { dir, places }
    }

    fn write(&self, client: Client, content: impl AsRef<[u8]>) -> PathBuf {
        let file = self.places.file(client);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        file
    }

    fn look(&self, client: Client) -> Row {
        look(&self.places, client, Path::new(PROGRAM))
    }

    /// Nothing but these is in the folder of the file: no lock, no half-written file.
    fn is_tidy(&self, client: Client) -> bool {
        let file = self.places.file(client);
        let entries = fs::read_dir(file.parent().unwrap()).unwrap();
        entries.count() == 1
    }
}

fn key<T: std::fmt::Debug>(result: Done<T>) -> String {
    match result.unwrap_err() {
        Stop::Cancelled => "cancelled".into(),
        Stop::Failed(lines) => {
            assert!(lines[0].exists(), "{lines:?}");
            lines[0].key.clone()
        }
    }
}

const SAMPLES: [(Client, &str); 2] = [(Client::Claude, CLAUDE), (Client::Codex, CODEX)];

#[test]
fn the_window_sees_each_step_and_the_file_comes_back() {
    for (client, text) in SAMPLES {
        for mark in ["", "\u{feff}"] {
            let home = Home::new();
            assert_eq!(home.look(client).state, State::Missing);
            let file = home.write(client, format!("{mark}{text}"));
            assert_eq!(home.look(client).state, State::Free);
            assert!(!put(&home.places, &Console, client, &server(Level::Read)).unwrap());
            let row = home.look(client);
            assert_eq!((row.state, row.level), (State::Added, Some(Level::Read)));
            // As long as before: only the time of the file says that it is another one.
            assert!(put(&home.places, &Console, client, &server(Level::Play)).unwrap());
            assert_eq!(home.look(client).level, Some(Level::Play));
            let elsewhere = Server::new(r"D:\old\jaxe-launcher.exe", Level::Play);
            put(&home.places, &Console, client, &elsewhere).unwrap();
            assert_eq!(home.look(client).state, State::Moved);
            cut(&home.places, &Console, client).unwrap();
            assert_eq!(home.look(client).state, State::Free);
            assert_eq!(fs::read_to_string(&file).unwrap(), format!("{mark}{text}"));
            assert!(home.is_tidy(client));
        }
    }
}

#[test]
fn somebody_elses_entry_is_replaced_only_after_asking_and_never_removed() {
    let claude = r#"{"mcpServers":{"jaxe":{"command":"node","args":["x.js"],"timeout":9}}}"#;
    let codex = "[mcp_servers.jaxe]\nurl = \"https://example.com/mcp\"\ntimeout = 9\n";
    for (client, text) in [(Client::Claude, claude), (Client::Codex, codex)] {
        let home = Home::new();
        let file = home.write(client, text);
        assert_eq!(home.look(client).state, State::Other);
        for button in [None, Some(1)] {
            let ui = answers(button);
            let result = put(&home.places, &ui, client, &server(Level::Read));
            assert_eq!(key(result), "cancelled");
            assert_eq!(*ui.1.lock().unwrap(), ["mcp.replace"]);
        }
        assert_eq!(key(cut(&home.places, &Console, client)), "mcp.notOurs");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        put(
            &home.places,
            &answers(Some(0)),
            client,
            &server(Level::Read),
        )
        .unwrap();
        assert_eq!(home.look(client).state, State::Added);
        let after = fs::read_to_string(&file).unwrap();
        assert!(!after.contains("timeout"), "{after}");
    }
}

#[test]
fn an_assistant_that_was_never_started_gets_no_files() {
    let home = Home::new();
    // Other programs put things there, and Claude Code its backups.
    fs::create_dir_all(home.dir.path().join(".claude").join("backups")).unwrap();
    for client in Client::ALL {
        let result = put(&home.places, &Console, client, &server(Level::Read));
        assert_eq!(key(result), "mcp.missing");
        assert_eq!(home.look(client).state, State::Missing);
    }
    assert_eq!(fs::read_dir(home.dir.path()).unwrap().count(), 1);
    // Codex without a setting so far.
    fs::create_dir(home.dir.path().join(".codex")).unwrap();
    assert_eq!(home.look(Client::Codex).state, State::Free);
    put(&home.places, &Console, Client::Codex, &server(Level::Read)).unwrap();
    assert_eq!(home.look(Client::Codex).state, State::Added);
}

#[test]
fn the_files_are_where_the_assistants_look_for_them() {
    let dir = TempDir::new("mcp-places").unwrap();
    let at = |path: &str| dir.path().join(path);
    let usual = Places::at(dir.path().to_owned());
    assert_eq!(usual.file(Client::Claude), at(".claude.json"));
    assert_eq!(usual.file(Client::Codex), at(".codex/config.toml"));
    let moved = Places::moved(at("c"), at("x"));
    assert_eq!(moved.file(Client::Claude), at("c/.claude.json"));
    assert_eq!(moved.file(Client::Codex), at("x/config.toml"));
    for (places, folder) in [(usual, ".claude"), (moved, "c")] {
        fs::create_dir(at(folder)).unwrap();
        fs::write(at(folder).join(".config.json"), "{}").unwrap();
        assert_eq!(places.file(Client::Claude), at(folder).join(".config.json"));
    }
}

#[test]
fn a_read_only_file_stays_as_it_is() {
    for (client, text) in SAMPLES {
        let home = Home::new();
        let file = home.write(client, text);
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&file, locked).unwrap();
        let result = put(&home.places, &Console, client, &server(Level::Read));
        assert_eq!(key(result), "mcp.readOnly");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert!(home.is_tidy(client));
        fs::set_permissions(&file, writable).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_link_stays_one_and_the_file_stays_private() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for (client, text) in SAMPLES {
        let home = Home::new();
        let real = home.dir.path().join("real").join("list");
        crate::files::write_whole(&real, text.as_bytes()).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let file = home.places.file(client);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        symlink(&real, &file).unwrap();
        put(&home.places, &Console, client, &server(Level::Read)).unwrap();
        assert_eq!(home.look(client).state, State::Added);
        assert!(crate::files::is_link(&file));
        let mode = fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn what_somebody_else_saves_meanwhile_stays() {
    for (client, text) in SAMPLES {
        let home = Home::new();
        let file = home.write(client, text);
        let news = if client == Client::Claude {
            text.replace("\"numStartups\": 12", "\"numStartups\": 13")
        } else {
            text.replace("gpt-5", "gpt-6")
        };
        let first = std::cell::Cell::new(true);
        change(&file, &Console, client, |text| {
            // Between reading and replacing.
            if first.replace(false) {
                fs::write(&file, &news).unwrap();
            }
            client.put(text, &server(Level::Read)).map(Some)
        })
        .unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert_eq!(after, client.put(&news, &server(Level::Read)).unwrap());

        // One that never stops wins.
        let count = std::cell::Cell::new(0);
        let result = change(&file, &Console, client, |text| {
            count.set(count.get() + 1);
            fs::write(&file, format!("{news}{}", " ".repeat(count.get()))).unwrap();
            Ok(Some(format!("{text}\n")))
        });
        assert_eq!(key(result), "mcp.busy");
        let after = fs::read_to_string(&file).unwrap();
        assert_eq!(after.trim_end(), news.trim_end());
        assert!(home.is_tidy(client));
    }
}

#[test]
fn claude_codes_own_lock_is_waited_for() {
    let home = Home::new();
    let file = home.write(Client::Claude, CLAUDE);
    let lock = home.dir.path().join(".claude.json.lock");
    fs::create_dir(&lock).unwrap();
    let news = CLAUDE.replace("\"numStartups\": 12", "\"numStartups\": 13");
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(300));
            fs::write(&file, &news).unwrap();
            fs::remove_dir(&lock).unwrap();
        });
        put(&home.places, &Console, Client::Claude, &server(Level::Read)).unwrap();
    });
    let after = fs::read_to_string(&file).unwrap();
    assert_eq!(after, json::put(&news, &server(Level::Read)).unwrap());
    assert!(home.is_tidy(Client::Claude));
}

#[test]
fn the_facts_and_the_level_go_through_the_launcher() {
    let test = testing::ctx("mcp-clients");
    let claude = test.file("local/.claude.json", CLAUDE);
    let codex = test.file("local/.codex/config.toml", CODEX);
    let fact = || {
        show(&test.ctx);
        test.facts()["mcp"]["clients"].clone()
    };
    let row = |id: &str, state: &str, level: Value, file: &str| json!({ "id": id, "state": state, "level": level, "file": file });
    let files = (".claude.json", "config.toml");
    assert_eq!(
        fact(),
        json!([
            row("claude", "free", Value::Null, files.0),
            row("codex", "free", Value::Null, files.1),
        ])
    );
    // Nobody has it yet, so there is nothing to change.
    assert_eq!(set_level(&test.ctx, &Console, Level::Read), Ok(None));
    add(&test.ctx, &Console, Client::Codex, Level::Read).unwrap();
    assert!(
        set_level(&test.ctx, &Console, Level::Play)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        fact(),
        json!([
            row("claude", "free", Value::Null, files.0),
            row("codex", "added", json!("Play"), files.1),
        ])
    );
    assert_eq!(fs::read_to_string(claude).unwrap(), CLAUDE);
    remove(&test.ctx, &Console, Client::Codex).unwrap();
    assert_eq!(fs::read_to_string(codex).unwrap(), CODEX);
}

#[test]
fn a_level_is_read_whatever_its_case_and_an_unknown_one_is_none() {
    for level in [Level::Read, Level::Settings, Level::Play] {
        assert_eq!(Level::parse(&level.name().to_uppercase()), Some(level));
        assert_eq!(server(level).level(), Some(level));
    }
    for args in [vec!["-Mcp"], vec!["-Mcp", "All"]] {
        let args = args.into_iter().map(str::to_owned).collect();
        let command = r"C:\Games\jaxe\jaxe-launcher.exe".to_owned();
        let server = Server { command, args };
        assert!(server.is_ours() && server.level().is_none());
    }
}

#[test]
fn another_program_with_such_an_argument_is_not_a_launcher() {
    let ours = |command: &str, args: &[&str]| {
        let args = args.iter().map(|&arg| arg.to_owned()).collect();
        let command = command.to_owned();
        Server { command, args }.is_ours()
    };
    for (command, args) in [
        ("docker", &["run", "x", "-mcp"][..]),
        ("docker", &["run", "jaxe", "-mcp", "Read"]),
        ("tool.exe", &["-mcp"]),
        (r"C:\jaxe\tool.exe", &["-mcp", "serve"]),
        ("jaxe-launcher.exe", &[]),
    ] {
        assert!(!ours(command, args), "{command} {args:?}");
    }
    // Renamed by the player, and one of a later version with another level.
    assert!(ours(r"D:\start.exe", &["-Mcp", "read"]));
    assert!(ours("/x/jaxe-launcher", &["-mcp", "Everything"]));
}

#[test]
fn the_window_is_told_before_a_job_ends() {
    let test = testing::ctx("mcp-job");
    test.file("local/.claude.json", CLAUDE);
    let input = json!({ "client": "claude", "level": "Read" });
    super::super::action(&test.ctx, "add", input).unwrap();
    while !test.events().iter().any(|(_, e)| e["type"] == "ended") {
        thread::sleep(Duration::from_millis(5));
    }
    let events = test.events();
    let at = |is: &dyn Fn(&Value) -> bool| events.iter().position(|(_, e)| is(e)).unwrap();
    let told = at(&|e| e["value"]["clients"][0]["state"] == "added");
    assert!(told < at(&|e| e["type"] == "ended"));
    for (name, input) in [
        ("add", json!({ "client": "claude", "level": "All" })),
        ("add", json!({ "client": "../x", "level": "Read" })),
        ("remove", json!(null)),
        ("run", json!(null)),
    ] {
        let refused = super::super::action(&test.ctx, name, input);
        assert_eq!(refused, Err(crate::actions::Refusal::Unknown), "{name}");
    }
}

/// With the real programs, each with an empty home of its own. They start the server to see whether it answers, and talk
/// to no model:
/// `JAXE_CLAUDE=/path/to/claude JAXE_CODEX=/path/to/codex cargo test real_assistants -- --ignored`
///
/// On Windows `JAXE_LAUNCHER` is also needed, a built `jaxe-launcher.exe`: a copy of it is what they start.
#[test]
#[ignore = "needs Claude Code and Codex"]
fn the_real_assistants_read_what_was_written() {
    use std::process::{Command, Stdio};
    for (client, variable) in [
        (Client::Claude, "JAXE_CLAUDE"),
        (Client::Codex, "JAXE_CODEX"),
    ] {
        let home = Home::new();
        let dir = home.dir.path();
        // It prints nothing and stands in for the launcher.
        #[cfg(unix)]
        let program = dir.join(r#"Jörg "JD" O'Neil & Co 100% ^!/jaxe-launcher.exe"#);
        #[cfg(unix)]
        testing::program(&program, "exit 0");
        // The launcher itself, in an install.
        #[cfg(windows)]
        let program = dir.join(r"Jörg JD O'Neil & Co 100% ^!\jaxe-launcher.exe");
        #[cfg(windows)]
        {
            fs::create_dir_all(program.parent().unwrap()).unwrap();
            fs::copy(std::env::var_os("JAXE_LAUNCHER").unwrap(), &program).unwrap();
            fs::write(program.with_file_name("jaxe.ps1"), "").unwrap();
            fs::write(program.with_file_name("jaxe.ini"), "Shortcut=Made\r\n").unwrap();
        }
        let program = program.to_str().unwrap();
        let path = std::env::var_os(variable).expect(variable);
        let run = |args: &[&str]| {
            let mut command = Command::new(&path);
            command.args(["mcp"]).args(args).env_clear();
            #[cfg(unix)]
            command.env("PATH", "/usr/bin:/bin");
            #[cfg(windows)]
            {
                for name in ["SystemRoot", "SystemDrive", "ComSpec", "PATHEXT"] {
                    command.env(name, std::env::var_os(name).unwrap());
                }
                command.env("PATH", crate::process::system32(""));
                for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
                    command.env(name, dir);
                }
            }
            let output = command
                .env("HOME", dir)
                .env("CLAUDE_CONFIG_DIR", dir)
                .env("CODEX_HOME", dir.join(".codex"))
                .env("DISABLE_AUTOUPDATER", "1")
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .current_dir(dir)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let text = if client == Client::Claude {
            CLAUDE
        } else {
            CODEX
        };
        let file = home.write(client, text);
        for level in [Level::Read, Level::Play] {
            put(&home.places, &Console, client, &Server::new(program, level)).unwrap();
            println!("{}", fs::read_to_string(&file).unwrap());
            let (one, all) = (run(&["get", "jaxe"]), run(&["list"]));
            println!("{one}\n{all}");
            for text in [&one, &all] {
                assert!(text.contains(program), "{text}");
                assert!(text.contains(&format!("-Mcp {}", level.name())), "{text}");
            }
            assert!(all.contains("other"), "{all}");
        }
        cut(&home.places, &Console, client).unwrap();
        assert!(!run(&["list"]).contains("jaxe"));
        // And the other way round: what the assistant wrote itself is known here.
        run(&match client {
            Client::Claude => vec![
                "add", "--scope", "user", "jaxe", "--", program, "-Mcp", "Read",
            ],
            Client::Codex => vec!["add", "jaxe", "--", program, "-Mcp", "Read"],
        });
        let row = look(&home.places, client, Path::new(program));
        assert_eq!((row.state, row.level), (State::Added, Some(Level::Read)));
        cut(&home.places, &Console, client).unwrap();
        assert!(!run(&["list"]).contains("jaxe"));
        if client == Client::Claude {
            // Many at once: what Claude Code says it saved is there afterwards, and so is what the launcher saved.
            // The sample has half a character, which `Value` cannot read.
            home.write(client, CLAUDE.replace(r"\ud83d", ""));
            let names: Vec<String> = (0..8).map(|n| format!("many{n}")).collect();
            let add = |name: &str| {
                run(&["add", "--scope", "user", name, "--", program]).contains("Added")
            };
            let mut rounds = 0;
            let saved: Vec<bool> = thread::scope(|scope| {
                let all: Vec<_> = names.iter().map(|name| scope.spawn(|| add(name))).collect();
                while !all.iter().all(|one| one.is_finished()) {
                    put(&home.places, &Console, client, &server(Level::Read)).unwrap();
                    cut(&home.places, &Console, client).unwrap();
                    rounds += 1;
                    thread::sleep(Duration::from_millis(100));
                }
                all.into_iter().map(|one| one.join().unwrap()).collect()
            });
            println!("changed {rounds} times meanwhile, {saved:?}");
            assert!(saved.contains(&true));
            put(&home.places, &Console, client, &server(Level::Read)).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            let all: Value = serde_json::from_str(&text).unwrap();
            let there = |name: &str| all["mcpServers"][name].is_object();
            assert!(there("jaxe") && there("other"), "{text}");
            let kept: Vec<bool> = names.iter().map(|name| there(name)).collect();
            assert_eq!(kept, saved, "{text}");
        }
    }
}
