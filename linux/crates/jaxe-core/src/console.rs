//! A transport supplies a request. Only the thread that owns the registry dispatches it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub const VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub version: u32,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

pub type Outcome = Result<Value, Error>;

#[derive(Debug, Serialize, Deserialize)]
pub struct Reply {
    pub version: u32,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

impl From<Outcome> for Reply {
    fn from(outcome: Outcome) -> Self {
        let (result, error) = match outcome {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            version: VERSION,
            ok: error.is_none(),
            result,
            error,
        }
    }
}

/// A handler starts on the title thread. Work that waits for future frames or
/// reads a script returns here and runs on the requesting worker.
pub type Job = Box<dyn FnOnce(&mut JobContext<'_>) -> Outcome + Send>;

/// A script can stop before submitting another command if its client has gone.
/// A final close can defer process exit until the transport has flushed its reply.
pub struct JobContext<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    pub until_flushed: Option<Box<dyn Send>>,
}

pub type Events = Box<dyn FnMut(Duration) -> Result<Option<Value>, Error> + Send>;
pub enum Dispatch {
    Now(Reply),
    Later(Job),
    Watch(Events),
}

/// Prepare a mutation first so benchmark evidence is marked after validation but
/// before the first write, even when saving the result fails.
pub type Action = Box<dyn FnOnce() -> Outcome>;
#[derive(Clone, Copy)]
pub enum Handler {
    Deferred(fn(&[String]) -> Result<Job, Error>),
    Subscribe(fn(&[String]) -> Result<Events, Error>),
    Query(fn(&Registry, &[String]) -> Outcome),
    Prepare(fn(&[String]) -> Result<Action, Error>),
}

#[derive(Serialize)]
pub struct Command {
    pub name: &'static str,
    pub alias: &'static str,
    pub help: &'static str,
    pub arguments: Value,
    pub changes_state: bool,
    pub benchmark_safe: bool,
    pub confirmation: &'static str,
    #[serde(skip)]
    pub handler: Handler,
}

fn valid(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

type Callback = dyn Fn(&[String]) -> Outcome + Send + Sync;

#[derive(Serialize)]
struct ModCommand {
    name: String,
    help: String,
    arguments: Value,
    changes_state: bool,
    benchmark_safe: bool,
    confirmation: &'static str,
    #[serde(skip)]
    handler: Arc<Callback>,
}

// Modules may register after the runtime has created its registry. Never call a
// module while holding the registration lock.
static MODS: Mutex<Vec<ModCommand>> = Mutex::new(Vec::new());

pub fn register_mod(
    name: String,
    help: String,
    arguments: Value,
    handler: impl Fn(&[String]) -> Outcome + Send + Sync + 'static,
) -> Result<(), Error> {
    let mut commands = MODS.lock().unwrap_or_else(|e| e.into_inner());
    if !name.starts_with("mod.")
        || name.split('.').count() != 3
        || !name.split('.').all(valid)
        || help.trim().is_empty()
        || help.lines().count() != 1
        || !arguments.is_array()
        || commands.iter().any(|c| c.name == name)
    {
        return Err(Error::new("invalid_registration", name));
    }
    commands.push(ModCommand {
        name,
        help,
        arguments,
        changes_state: true,
        benchmark_safe: false,
        confirmation: "never",
        handler: Arc::new(handler),
    });
    let description = json!(commands.last().unwrap());
    drop(commands);
    crate::console_overlay::registered(description);
    Ok(())
}

#[derive(Default)]
pub struct Registry {
    commands: Vec<Command>,
}

impl Registry {
    pub fn register(&mut self, command: Command) -> Result<(), Error> {
        if command.name.starts_with("mod.")
            || !command.name.contains('.')
            || !command.name.split('.').all(valid)
            || !valid(command.alias)
            || self
                .commands
                .iter()
                .any(|c| c.name == command.name || c.alias == command.alias)
        {
            return Err(Error::new("invalid_registration", command.name));
        }
        self.commands.push(command);
        Ok(())
    }

    pub fn describe(&self) -> Value {
        let mut result: Vec<_> = self.commands.iter().map(|c| json!(c)).collect();
        result.extend(
            MODS.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|c| json!(c)),
        );
        Value::Array(result)
    }

    pub fn dispatch(&self, request: Request, mark_unsafe: impl FnOnce()) -> Reply {
        match self.begin(request, mark_unsafe) {
            Dispatch::Now(reply) => reply,
            _ => Err(Error::new(
                "async_command",
                "This command needs a background client",
            ))
            .into(),
        }
    }

    pub fn begin(&self, request: Request, mark_unsafe: impl FnOnce()) -> Dispatch {
        let immediate = |outcome: Outcome| Dispatch::Now(outcome.into());
        if request.version != VERSION {
            return immediate(Err(Error::new(
                "unsupported_version",
                format!("Expected version {VERSION}"),
            )));
        }
        if request.command.starts_with("mod.") {
            let handler = MODS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|c| c.name == request.command)
                .map(|c| Arc::clone(&c.handler));
            if let Some(handler) = handler {
                mark_unsafe();
                return immediate(handler(&request.args));
            }
        }
        let Some(command) = self
            .commands
            .iter()
            .find(|c| c.name == request.command || c.alias == request.command)
        else {
            let names = self.commands.iter().flat_map(|c| [c.alias, c.name]);
            return immediate(Err(Error::new("unknown_command", unknown(&request.command, names))));
        };
        let args = &request.args;
        match command.handler {
            Handler::Query(query) => immediate(query(self, args)),
            Handler::Prepare(prepare) => immediate(prepare(args).and_then(|apply| {
                if !command.benchmark_safe {
                    mark_unsafe();
                }
                apply()
            })),
            Handler::Deferred(start) => {
                start(args).map_or_else(|e| immediate(Err(e)), Dispatch::Later)
            }
            Handler::Subscribe(start) => {
                start(args).map_or_else(|e| immediate(Err(e)), Dispatch::Watch)
            }
        }
    }
}

/// The registered name nearest to a mistyped one, when one is near enough to be meant.
pub fn nearest<'a>(typed: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    fn distance(a: &str, b: &str) -> usize {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, x) in a.chars().enumerate() {
            let mut last = row[0];
            row[0] = i + 1;
            for (j, y) in b.iter().enumerate() {
                let next = (last + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
                last = std::mem::replace(&mut row[j + 1], next);
            }
        }
        row[b.len()]
    }
    // A key typed without its table (`ray_tracing`) means the key that ends with it.
    let leaf = |name: &'a str| name.rsplit('.').next().unwrap_or(name);
    names
        .into_iter()
        .map(|name| (distance(typed, name).min(distance(typed, leaf(name))), name))
        .filter(|(far, _)| *far <= typed.len().max(3) / 3)
        .min_by_key(|(far, _)| *far)
        .map(|(_, name)| name)
}

/// An unknown name's message: the name, and the one probably meant.
pub fn unknown<'a>(typed: &str, names: impl IntoIterator<Item = &'a str>) -> String {
    match nearest(typed, names) {
        Some(name) => format!("{typed}. Did you mean {name}?"),
        None => typed.to_owned(),
    }
}

fn shown(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

fn mib(bytes: &Value) -> u64 {
    bytes.as_u64().unwrap_or(0) >> 20
}

fn rate(value: &Value) -> String {
    value.as_f64().map_or_else(|| "-".to_owned(), |fps| format!("{fps:.1}"))
}

/// A reply for a person, in ASCII: the overlay's font draws nothing else.
pub fn plain(out: &mut impl Write, result: &Value) -> io::Result<()> {
    if let Some(commands) = result["commands"].as_array() {
        let wide = |key: &str| commands.iter().filter_map(|c| c[key].as_str()).map(str::len).max().unwrap_or(0);
        let (alias, name) = (wide("alias").max(3), wide("name"));
        for command in commands {
            writeln!(
                out,
                "{:alias$}  {:name$}  {}",
                command["alias"].as_str().unwrap_or("mod"),
                command["name"].as_str().unwrap_or_default(),
                command["help"].as_str().unwrap_or_default()
            )?;
        }
        if let Some(settings) = result["settings"].as_object() {
            let key_wide = settings.keys().map(String::len).max().unwrap_or(0);
            writeln!(out)?;
            for (key, setting) in settings {
                let choices = if let Some(values) = setting["values"].as_array() {
                    values.iter().map(shown).collect::<Vec<_>>().join(" | ")
                } else {
                    format!(
                        "{} to {} by {}",
                        setting["min"], setting["max"], setting["step"]
                    )
                };
                let note = if setting["pinned"] == true {
                    " (pinned)"
                } else if setting["next_launch"] == true {
                    " (next launch)"
                } else {
                    ""
                };
                writeln!(out, "{key:key_wide$}  {choices}{note}")?;
            }
        }
    } else if let (Some(true), Some(waiting)) = (result["saved"].as_bool(), result["next_launch"].as_array()) {
        if waiting.is_empty() {
            writeln!(out, "Saved and applied.")?;
        } else {
            let keys = waiting.iter().map(shown).collect::<Vec<_>>().join(", ");
            writeln!(out, "Saved. Applies at the next launch: {keys}")?;
            writeln!(out, "Use restart to apply now. Progress since the last save is lost.")?;
        }
    } else if let (Some(mean), Some(time)) = (result["mean_fps"].as_f64(), result["duration_ns"].as_u64()) {
        writeln!(
            out,
            "{mean:.1} FPS over {} s ({} frames)  1% low {}  0.1% low {}  card memory {} MiB",
            time / 1_000_000_000,
            result["frames"],
            rate(&result["low_1_fps"]),
            rate(&result["low_0_1_fps"]),
            mib(&result["vram_bytes"])
        )?;
    } else if let Some(kinds) = result["kinds"].as_array() {
        writeln!(
            out,
            "Card memory {} MiB of {} MiB budget, {} MiB being returned. {} render targets, {} depth targets made.",
            mib(&result["vram_bytes"]),
            mib(&result["budget_bytes"]),
            mib(&result["returning_bytes"]),
            result["render_targets"],
            result["depth_targets"]
        )?;
        let pager = &result["pager"];
        if pager.is_object() {
            writeln!(
                out,
                "Streamed textures on the card {} MiB, pager pressure {}, {} blocks taken back so far.",
                mib(&pager["card_bytes"]),
                pager["pressure"].as_str().unwrap_or("-"),
                pager["unbinds"]
            )?;
        }
        let wide = kinds.iter().filter_map(|k| k["place"].as_str()).map(str::len).max().unwrap_or(0).max(5);
        writeln!(out, "{:wide$}  blocks  capacity      used      free  MiB", "place")?;
        for kind in kinds {
            writeln!(
                out,
                "{:wide$}  {:6}  {:8}  {:8}  {:8}",
                kind["place"].as_str().unwrap_or("-"),
                kind["blocks"],
                mib(&kind["capacity_bytes"]),
                mib(&kind["used_bytes"]),
                mib(&kind["free_bytes"])
            )?;
        }
    } else if let Some(values) = result.as_object() {
        // KEY=VALUE, as `set` takes it back.
        for (key, value) in values {
            writeln!(out, "{key}={}", shown(value))?;
        }
    } else {
        writeln!(out, "{}", result.as_str().unwrap_or("OK"))?;
    }
    Ok(())
}

/// A slow reader loses its subscription instead of stalling a present or
/// silently producing a statistic with missing frames.
pub struct Feed<T> {
    active: AtomicBool,
    subscribers: Mutex<Vec<(Arc<()>, mpsc::SyncSender<T>)>>,
}

pub struct Subscription<'a, T> {
    feed: &'a Feed<T>,
    token: Arc<()>,
    rx: mpsc::Receiver<T>,
}

impl<T> std::ops::Deref for Subscription<'_, T> {
    type Target = mpsc::Receiver<T>;
    fn deref(&self) -> &Self::Target {
        &self.rx
    }
}

impl<T> Drop for Subscription<'_, T> {
    fn drop(&mut self) {
        let mut subscribers = self
            .feed
            .subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        subscribers.retain(|(token, _)| !Arc::ptr_eq(token, &self.token));
        self.feed
            .active
            .store(!subscribers.is_empty(), Ordering::Release);
    }
}

impl<T: Clone> Feed<T> {
    pub const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            subscribers: Mutex::new(Vec::new()),
        }
    }

    pub fn subscribe(&self, limit: usize) -> Subscription<'_, T> {
        let (tx, rx) = mpsc::sync_channel(limit);
        let token = Arc::new(());
        let mut subscribers = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        subscribers.push((token.clone(), tx));
        self.active.store(true, Ordering::Release);
        Subscription {
            feed: self,
            token,
            rx,
        }
    }

    pub fn publish(&self, make: impl FnOnce() -> T) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        let mut subscribers = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        let event = make();
        subscribers.retain(|(_, tx)| tx.try_send(event.clone()).is_ok());
        self.active
            .store(!subscribers.is_empty(), Ordering::Release);
    }
}

impl<T: Clone> Default for Feed<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_without_events_removes_the_subscription() {
        let feed = Feed::<u32>::new();
        let first = feed.subscribe(2);
        let second = feed.subscribe(2);
        drop(first);
        feed.publish(|| 2);
        assert_eq!(second.try_recv().unwrap(), 2);
        drop(second);
        feed.publish(|| panic!("unused feed"));
        assert!(feed.subscribers.lock().unwrap().is_empty());
    }

    fn command(name: &'static str, alias: &'static str) -> Command {
        Command {
            name,
            alias,
            help: "Return arguments.",
            arguments: json!([]),
            changes_state: true,
            benchmark_safe: false,
            confirmation: "never",
            handler: Handler::Prepare(|args| {
                let value = json!(args);
                Ok(Box::new(move || Ok(value)))
            }),
        }
    }

    #[test]
    fn registry_rejects_ambiguous_names_and_dispatches_both_spellings() {
        let mut registry = Registry::default();
        registry.register(command("test.echo", "echo")).unwrap();
        for (name, alias) in [
            ("other", "short"),
            ("test.echo", "new"),
            ("other.echo", "echo"),
            ("other.echo", "test.echo"),
        ] {
            assert!(registry.register(command(name, alias)).is_err());
        }
        for name in ["echo", "test.echo"] {
            let mut marked = false;
            let request = Request {
                version: 1,
                command: name.into(),
                args: vec!["arg".into()],
            };
            let reply = registry.dispatch(request, || marked = true);
            assert_eq!(
                json!(reply),
                json!({"version":1, "ok":true, "result":["arg"]})
            );
            assert!(marked);
        }
    }

    #[test]
    fn incompatible_requests_never_reach_the_handler() {
        let mut registry = Registry::default();
        registry.register(command("test.stop", "stop")).unwrap();
        for (version, name, code) in [
            (2, "stop", "unsupported_version"),
            (1, "unknown", "unknown_command"),
        ] {
            let reply = registry.dispatch(
                Request {
                    version,
                    command: name.into(),
                    args: vec![],
                },
                || panic!(),
            );
            assert_eq!(reply.error.unwrap().code, code);
            assert!(!reply.ok);
            assert!(reply.result.is_none());
        }
    }

    #[test]
    fn a_mistyped_name_is_answered_with_the_one_meant() {
        let names = ["get", "set", "measure", "display.ray_tracing", "graphics.grass_lod"];
        for (typed, meant) in [
            ("mesure", Some("measure")),
            ("ray_tracing", Some("display.ray_tracing")),
            ("display.raytracing", Some("display.ray_tracing")),
            ("grass_load", Some("graphics.grass_lod")),
            ("teleport", None),
            ("x", None),
        ] {
            assert_eq!(nearest(typed, names), meant, "{typed}");
        }
    }

    #[test]
    fn replies_for_people_say_what_happened_and_values_paste_back_into_set() {
        let text = |value: Value| {
            let mut out = Vec::new();
            plain(&mut out, &value).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(text(json!({"saved":true,"next_launch":[]})), "Saved and applied.\n");
        let waiting = text(json!({"saved":true,"next_launch":["display.hdr"]}));
        assert!(waiting.contains("display.hdr") && waiting.contains("restart"));
        let measured = text(json!({"mean_fps":83.44,"duration_ns":5_000_000_000u64,"frames":417,
            "low_1_fps":61.26,"low_0_1_fps":null,"vram_bytes":7u64 << 30,"source":"base_presents"}));
        assert!(measured.starts_with("83.4 FPS over 5 s (417 frames)") && measured.contains("7168 MiB"));
        assert_eq!(text(json!({"display.vsync":false,"graphics.lod_scale":1.25})),
            "display.vsync=false\ngraphics.lod_scale=1.25\n");
        // The overlay's font has no other characters.
        assert!((waiting + &measured).is_ascii());
    }
}
