//! The messages of the Model Context Protocol, as far as a server with nothing but tools needs them: JSON-RPC 2.0, one
//! message in a line. No reading, writing or tools in here.
//!
//! There are two generations. Since 2026-07-28 every request says in `_meta` which version it is written in, and there is
//! no session. Before that `initialize` settles the version for the whole process. Clients use either, so both are
//! answered, also side by side.

#[cfg(test)]
mod tests;

use serde_json::{Map, Value, json};

/// How the assistant's program shows this server. The clients' settings name it the same.
const NAME: &str = "jaxe";
const TITLE: &str = "Jaxe launcher";

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
pub const META_SUBSCRIPTION: &str = "io.modelcontextprotocol/subscriptionId";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    V2024_11_05,
    V2025_03_26,
    V2025_06_18,
    V2025_11_25,
    V2026_07_28,
}

impl Version {
    /// Settled with `initialize`, the newest first.
    const WITH_SESSION: [Self; 4] = [
        Self::V2025_11_25,
        Self::V2025_06_18,
        Self::V2025_03_26,
        Self::V2024_11_05,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::V2024_11_05 => "2024-11-05",
            Self::V2025_03_26 => "2025-03-26",
            Self::V2025_06_18 => "2025-06-18",
            Self::V2025_11_25 => "2025-11-25",
            Self::V2026_07_28 => "2026-07-28",
        }
    }

    /// Every request stands for itself.
    pub fn is_modern(self) -> bool {
        self >= Self::V2026_07_28
    }

    /// Several messages in one line, as an array. Came with one version and went with the next.
    pub fn has_batches(self) -> bool {
        self == Self::V2025_03_26
    }

    /// `readOnlyHint` and the others.
    pub fn has_annotations(self) -> bool {
        self >= Self::V2025_03_26
    }

    /// `structuredContent`, and a `title` beside the name.
    pub fn has_structure(self) -> bool {
        self >= Self::V2025_06_18
    }

    /// An error for a message without a readable id has none. JSON-RPC itself wants `null` there.
    fn may_lack_id(self) -> bool {
        self >= Self::V2025_11_25
    }

    /// For the `initialize` of a client that wants `name`: that version, or else the newest one that has sessions.
    fn settle(name: &str) -> Self {
        let mut all = Self::WITH_SESSION.into_iter();
        all.find(|version| version.name() == name)
            .unwrap_or(Self::WITH_SESSION[0])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Error {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl Error {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn parse(message: &str) -> Self {
        Self::new(-32700, format!("Parse error: {message}"))
    }

    pub fn request(message: &str) -> Self {
        Self::new(-32600, format!("Invalid request: {message}"))
    }

    pub fn method() -> Self {
        Self::new(-32601, "Method not found")
    }

    pub fn params(message: impl AsRef<str>) -> Self {
        Self::new(-32602, format!("Invalid params: {}", message.as_ref()))
    }

    pub fn internal() -> Self {
        Self::new(-32603, "Internal error in the launcher")
    }

    /// Lists only what a request can name for itself. The versions with a session begin with `initialize`.
    fn version(requested: &str) -> Self {
        Self {
            data: Some(
                json!({ "supported": [Version::V2026_07_28.name()], "requested": requested }),
            ),
            ..Self::new(-32022, "Unsupported protocol version")
        }
    }
}

/// A string or a whole number. Two are the same only when their kind is too.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Id(Value);

impl Id {
    pub fn read(value: &Value) -> Option<Self> {
        let fits = value.is_string() || value.is_i64() || value.is_u64();
        fits.then(|| Self(value.clone()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: Id,
    pub method: String,
    pub params: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Request(Request),
    Notification {
        method: String,
        params: Map<String, Value>,
    },
    /// An answer. This server asks nothing, so it belongs to nothing.
    Answer,
}

/// What is no message, with the id if that much can be read.
#[derive(Clone, Debug, PartialEq)]
pub struct Bad {
    pub id: Option<Id>,
    pub error: Error,
}

/// The JSON in a line. A mark at the start is what PowerShell puts there when it writes to a program.
pub fn decode(line: &[u8]) -> Result<Value, Error> {
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    let text = std::str::from_utf8(line).map_err(|_| Error::parse("the message is not UTF-8"))?;
    // What serde_json says can have a piece of the message in it. The place is enough.
    serde_json::from_str(text)
        .map_err(|e| Error::parse(&format!("this is not JSON, column {}", e.column())))
}

impl Message {
    pub fn read(value: Value) -> Result<Self, Box<Bad>> {
        let Value::Object(mut fields) = value else {
            let error = Error::request("a message has to be an object");
            return Err(Box::new(Bad { id: None, error }));
        };
        let id = fields.get("id").map(Id::read);
        let bad = |error| {
            let id = id.clone().flatten();
            Box::new(Bad { id, error })
        };
        if fields.get("jsonrpc") != Some(&json!("2.0")) {
            return Err(bad(Error::request("\"jsonrpc\" has to be \"2.0\"")));
        }
        let method = match fields.remove("method") {
            Some(Value::String(method)) => method,
            None if fields.contains_key("result") || fields.contains_key("error") => {
                return Ok(Self::Answer);
            }
            _ => return Err(bad(Error::request("\"method\" has to be a string"))),
        };
        if id == Some(None) {
            return Err(bad(Error::request(
                "\"id\" has to be a string or a whole number",
            )));
        }
        let params = match fields.remove("params") {
            Some(Value::Object(params)) => params,
            None | Some(Value::Null) => Map::new(),
            // Nobody waits for an answer to a notification, however it is written.
            Some(_) if id.is_none() => Map::new(),
            Some(_) => return Err(bad(Error::params("\"params\" has to be an object"))),
        };
        Ok(match id.flatten() {
            Some(id) => Self::Request(Request { id, method, params }),
            None => Self::Notification { method, params },
        })
    }
}

impl Request {
    /// The version this request is written in. `session`: what `initialize` settled, if there was one.
    pub fn version(&self, session: Option<Version>) -> Result<Version, Error> {
        let meta = self.params.get("_meta").and_then(Value::as_object);
        match meta.and_then(|meta| Some((meta, meta.get(META_VERSION)?))) {
            Some((meta, Value::String(name))) => {
                if name != Version::V2026_07_28.name() {
                    return Err(Error::version(name));
                }
                match meta.get(META_CAPABILITIES) {
                    Some(Value::Object(_)) => Ok(Version::V2026_07_28),
                    _ => Err(Error::params(format!(
                        "\"_meta\" needs \"{META_CAPABILITIES}\", an object"
                    ))),
                }
            }
            Some(_) => Err(Error::params(format!(
                "\"{META_VERSION}\" in \"_meta\" has to be a string"
            ))),
            None => session.ok_or_else(|| {
                Error::params(format!(
                    "\"_meta\" needs \"{META_VERSION}\" and \"{META_CAPABILITIES}\"; versions before {} begin with \
                     \"initialize\"",
                    Version::V2026_07_28.name()
                ))
            }),
        }
    }

    /// `initialize`: the version of the session, and the answer.
    pub fn initialize(&self, instructions: &str) -> Result<(Version, Value), Error> {
        let Some(Value::String(wanted)) = self.params.get("protocolVersion") else {
            return Err(Error::params("\"protocolVersion\" has to be a string"));
        };
        let version = Version::settle(wanted);
        let result = json!({
            "protocolVersion": version.name(),
            "capabilities": { "tools": {} },
            "serverInfo": server_info(version),
            "instructions": instructions,
        });
        Ok((version, result))
    }
}

/// The answer to `server/discover`.
pub fn discovered(instructions: &str) -> Value {
    json!({
        "supportedVersions": [Version::V2026_07_28.name()],
        "capabilities": { "tools": {} },
        "instructions": instructions,
        "ttlMs": KEPT_MS,
        "cacheScope": "private",
    })
}

/// How long a client may keep the list of tools. It is the same for as long as the server runs.
const KEPT_MS: u32 = 300_000;

/// The answer to `tools/list`.
pub fn listed(tools: Vec<Value>, version: Version) -> Value {
    let mut result = json!({ "tools": tools });
    if version.is_modern() {
        result["ttlMs"] = KEPT_MS.into();
        result["cacheScope"] = "private".into();
    }
    result
}

fn server_info(version: Version) -> Value {
    let mut info = json!({ "name": NAME, "version": env!("CARGO_PKG_VERSION") });
    if version.has_structure() {
        info["title"] = TITLE.into();
    }
    info
}

/// The message with the result of a request. `result` is an object.
pub fn answer(id: &Id, mut result: Value, version: Version) -> Value {
    if version.is_modern() {
        result["resultType"] = "complete".into();
        result["_meta"][META_SERVER] = server_info(version);
    }
    json!({ "jsonrpc": "2.0", "id": id.0, "result": result })
}

/// The message with an error. `version`: of the request, or of the session when no request can be read.
pub fn refusal(id: Option<&Id>, error: Error, version: Option<Version>) -> Value {
    let mut message = json!({ "jsonrpc": "2.0" });
    match id {
        Some(id) => message["id"] = id.0.clone(),
        None if version.is_some_and(|version| !version.may_lack_id()) => {
            message["id"] = Value::Null;
        }
        None => {}
    }
    message["error"] = json!({ "code": error.code, "message": error.message });
    if let Some(data) = error.data {
        message["error"]["data"] = data;
    }
    message
}

/// The first message of a subscription: which of the wanted news there will be. None, as the tools never change.
pub fn subscribed(id: &Id) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/subscriptions/acknowledged",
        "params": { "_meta": { META_SUBSCRIPTION: id.0 }, "notifications": {} },
    })
}

/// The last message of a subscription.
pub fn unsubscribed(id: &Id) -> Value {
    let result = json!({ "_meta": { META_SUBSCRIPTION: id.0 } });
    answer(id, result, Version::V2026_07_28)
}
