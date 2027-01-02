use std::io::{BufReader, Cursor};
use std::sync::mpsc::{Sender, channel};

use serde_json::json;

use super::*;
use crate::testing;

/// Passes on every line that is written to it.
struct Lines {
    line: Vec<u8>,
    to: Sender<Value>,
}

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            if *byte != b'\n' {
                self.line.push(*byte);
                continue;
            }
            let line = serde_json::from_slice(&std::mem::take(&mut self.line)).unwrap();
            self.to.send(line).map_err(|_| ErrorKind::BrokenPipe)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What a server without an install says to this input, all of it at once.
fn said(input: impl AsRef<[u8]>) -> Vec<Value> {
    let (to, from) = channel();
    let output = Lines { line: vec![], to };
    let input = BufReader::with_capacity(7, Cursor::new(input.as_ref().to_vec()));
    serve(Tools::over(Level::Read, None), input, output);
    from.try_iter().collect()
}

fn modern(id: i32, method: &str, params: Value) -> String {
    let mut params = params;
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string() + "\n"
}

fn initialize(version: &str) -> String {
    let params = json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": {} });
    json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": params }).to_string()
        + "\n"
}

fn error(answer: &Value) -> i64 {
    answer["error"]["code"].as_i64().unwrap_or_default()
}

#[test]
fn nothing_and_empty_lines_get_no_answer() {
    assert!(said("").is_empty());
    assert!(said("\n\r\n  \n").is_empty());
    assert!(said("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n").is_empty());
    assert!(said("{\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{}}\n").is_empty());
}

#[test]
fn a_line_that_is_too_long_is_refused_and_the_next_one_answered() {
    let long = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"{}\"}}\n",
        "x".repeat(LONGEST)
    );
    let answers = said(long + &modern(2, "tools/list", json!({})));
    assert_eq!(error(&answers[0]), -32600);
    assert!(answers[0].get("id").is_none());
    assert_eq!(answers[1]["id"], 2);
    let fits = "x".repeat(LONGEST);
    assert_eq!(error(&said(&fits)[0]), -32700, "read whole, and no JSON");
    assert_eq!(error(&said(fits + "x")[0]), -32600);
}

#[test]
fn a_last_line_without_an_end_and_one_with_a_windows_end_count() {
    let line = modern(1, "server/discover", json!({}));
    for text in [line.trim_end().to_owned(), line.replace('\n', "\r\n")] {
        assert_eq!(
            said(text)[0]["result"]["supportedVersions"],
            json!(["2026-07-28"])
        );
    }
}

#[test]
fn a_method_is_only_there_in_its_generation() {
    let ping = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
    assert_eq!(
        said(ping)[0]["result"],
        json!({}),
        "also before `initialize`"
    );
    assert_eq!(error(&said(modern(1, "ping", json!({})))[0]), -32601);
    assert_eq!(
        error(&said(modern(1, "resources/list", json!({})))[0]),
        -32601
    );
    let discover = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"server/discover\"}\n";
    let answers = said(initialize("2025-06-18") + discover);
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(error(&answers[1]), -32601);
}

#[test]
fn a_batch_is_answered_in_one_line_where_the_version_has_it() {
    let batch = r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/x"},7,
        {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"status"}},
        {"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}]"#;
    let batch = batch.replace('\n', "") + "\n";
    let answers = said(initialize("2025-03-26") + &batch);
    assert_eq!(answers.len(), 2);
    let answers = answers[1].as_array().unwrap();
    assert_eq!(answers.len(), 4, "{answers:?}");
    let of = |id: Value| answers.iter().find(|a| a["id"] == id).unwrap();
    assert_eq!(of(json!(1))["result"], json!({}));
    assert_eq!(of(json!(2))["result"]["isError"], true);
    assert_eq!(error(of(json!(3))), -32600);
    assert_eq!(error(of(Value::Null)), -32600);

    for version in ["2024-11-05", "2025-06-18", "2025-11-25"] {
        let answers = said(initialize(version) + &batch);
        assert_eq!(answers.len(), 2);
        assert_eq!(error(&answers[1]), -32600, "{version}");
    }
    let only_news = "[{\"jsonrpc\":\"2.0\",\"method\":\"notifications/x\"}]\n";
    assert_eq!(said(initialize("2025-03-26") + only_news).len(), 1);
    assert_eq!(error(&said(initialize("2025-03-26") + "[]\n")[1]), -32600);
}

#[test]
fn a_subscription_is_confirmed_and_ends_with_the_server() {
    let listen = modern(
        4,
        "subscriptions/listen",
        json!({ "notifications": { "toolsListChanged": true } }),
    );
    let answers = said(listen.clone() + &listen);
    let id = "io.modelcontextprotocol/subscriptionId";
    assert_eq!(
        answers[0]["method"],
        "notifications/subscriptions/acknowledged"
    );
    assert_eq!(answers[0]["params"]["_meta"][id], 4);
    assert_eq!(error(&answers[1]), -32600, "the id is in use");
    assert_eq!(answers[2]["result"]["_meta"][id], 4);
    let cancel = "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/cancelled\",\"params\":{\"requestId\":4}}\n";
    assert_eq!(said(listen + cancel).len(), 1);
}

#[test]
fn a_call_that_was_cancelled_is_not_answered_and_its_id_can_be_used_again() {
    let test = testing::ctx("mcp-cancel");
    let (to, from) = channel();
    let output = Lines { line: vec![], to };
    let (look, looks) = sync_channel(WAITING);
    let server = Arc::new(Server {
        tools: Tools::over(Level::Read, Some(test.ctx.clone())),
        output: Mutex::new(Box::new(output)),
        closed: AtomicBool::new(false),
        session: Mutex::default(),
        open: Mutex::default(),
        look: look.clone(),
        change: look,
    });
    // No thread works, so the calls wait for as long as the test wants.
    let call = modern(1, "tools/call", json!({ "name": "status" }));
    let line = |text: &str| server.line(Line::Text(text.as_bytes().to_vec()));
    line(&call);
    line(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#);
    line(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}}"#);
    line(&call);
    let [first, second] = [(); 2].map(|()| looks.recv().unwrap());
    assert!(first.stop.load(Ordering::Relaxed) && !second.stop.load(Ordering::Relaxed));
    server.end(&first, Ok(Ok(tools::Found::Text("too late".into()))));
    assert!(from.try_recv().is_err());
    server.call(second);
    assert_eq!(from.try_recv().unwrap()["id"], 1);
    assert!(from.try_recv().is_err());

    for id in 0..WAITING as i32 {
        line(&modern(id, "tools/call", json!({ "name": "status" })));
    }
    assert!(from.try_recv().is_err());
    line(&modern(100, "tools/call", json!({ "name": "status" })));
    let full = from.try_recv().unwrap();
    assert_eq!(
        (&full["id"], &full["result"]["isError"]),
        (&json!(100), &json!(true))
    );
}

#[test]
fn a_call_that_is_wrong_is_told_so() {
    let call = |params: Value| said(modern(1, "tools/call", params)).remove(0);
    for wrong in [
        json!({}),
        json!({ "name": 1 }),
        json!({ "name": "delete_everything" }),
        json!({ "name": "status", "arguments": [1] }),
    ] {
        assert_eq!(error(&call(wrong)), -32602);
    }
    let not_here = call(json!({ "name": "status" }));
    assert_eq!(not_here["result"]["isError"], true, "there is no install");
}
