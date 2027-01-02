//! Puts the launcher on the assistants' own lists of MCP servers, and takes it off again.
//!
//! The launcher edits their files itself. Their commands do less well what matters here, as tried with Claude Code
//! 2.1.357 and Codex 0.179.0: `claude mcp add` writes the whole file anew, with rounded numbers, and refuses a name that
//! is there; `codex mcp add` replaces somebody else's entry without asking, drops what the player set for ours, changes
//! line ends, and loses what another Codex saves at the same moment. Both would also have to be found first.

mod file;
mod json;
mod places;
#[cfg(test)]
mod tests;
mod toml;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::Level;
use crate::ctx::Ctx;
use crate::files::is_busy;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Stop, Ui};
use places::Places;

/// The server's name in every assistant.
const NAME: &str = "jaxe";
/// The first argument of a launcher's entry. The level comes after it.
const SWITCH: &str = "-Mcp";
/// How often to start again when the file was changed in between.
const TRIES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    Claude,
    /// Its command line, its app and its editor extension have one file.
    Codex,
}

/// The file is not what its assistant would read. What is wrong stays out of messages: the file can hold keys.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Broken;

/// An entry of a list of servers, as far as the launcher looks at it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Server {
    command: String,
    args: Vec<String>,
}

impl Server {
    fn new(program: &str, level: Level) -> Self {
        Self {
            command: program.to_owned(),
            args: vec![SWITCH.to_owned(), level.name().to_owned()],
        }
    }

    /// Whether a launcher made it, this one or another. Other programs can have such an argument too.
    fn is_ours(&self) -> bool {
        let program = self.command.rsplit(['\\', '/']).next().unwrap_or_default();
        let is_jaxe = || program.to_lowercase().contains(NAME);
        let mut args = self.args.iter();
        args.next()
            .is_some_and(|arg| arg.eq_ignore_ascii_case(SWITCH))
            && (args.next().is_some_and(|arg| Level::parse(arg).is_some()) || is_jaxe())
    }

    fn level(&self) -> Option<Level> {
        Level::parse(self.args.get(1).filter(|_| self.is_ours())?)
    }
}

fn spliced(text: &str, place: Range<usize>, new: &str) -> String {
    [&text[..place.start], new, &text[place.end..]].concat()
}

impl Client {
    const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// The entry with the launcher's name, whoever made it.
    fn find(self, text: &str) -> Result<Option<Server>, Broken> {
        match self {
            Self::Claude => json::find(text),
            Self::Codex => toml::find(text),
        }
    }

    /// The text with the entry. What the player added to ours stays; somebody else's is replaced.
    fn put(self, text: &str, server: &Server) -> Result<String, Broken> {
        match self {
            Self::Claude => json::put(text, server),
            Self::Codex => toml::put(text, server),
        }
    }

    /// The text without the entry.
    fn cut(self, text: &str) -> Result<String, Broken> {
        match self {
            Self::Claude => json::cut(text),
            Self::Codex => toml::cut(text),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum State {
    /// The assistant is not on this PC, or was never started.
    Missing,
    Free,
    Added,
    /// Ours, but not for this program: another install, or this one before it was moved.
    Moved,
    /// Somebody else's server has the name.
    Other,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Row {
    id: Client,
    state: State,
    level: Option<Level>,
    /// The name of the assistant's file, without its folder.
    file: String,
}

/// Tells the window which assistants there are and which have the launcher.
pub fn show(ctx: &Ctx) {
    #[derive(Serialize)]
    struct Fact<'a> {
        clients: Vec<Row>,
        /// What an entry made by hand has to start. Only shown: the window never sends it back.
        program: &'a str,
    }
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let places = Places::of(&ctx.install);
    let clients = Client::ALL.map(|client| look(&places, client, &program));
    ctx.fact(
        "mcp",
        &Fact {
            clients: clients.into(),
            program: program.to_str().unwrap_or_default(),
        },
    );
}

fn look(places: &Places, client: Client, program: &Path) -> Row {
    let file = places.file(client);
    let (state, level) = if !places.has(client) {
        (State::Missing, None)
    } else {
        match known(client, &file) {
            Err(Broken) => (State::Unreadable, None),
            Ok(None) => (State::Free, None),
            Ok(Some(server)) if !server.is_ours() => (State::Other, None),
            Ok(Some(server)) => {
                // Windows does not tell upper and lower case apart. The file itself is not looked at: it can be on a
                // drive that is not there now, which takes long to find out.
                let lower = |path: &str| path.to_lowercase();
                let here = lower(&server.command) == lower(&program.to_string_lossy());
                match server.level() {
                    Some(level) if here => (State::Added, Some(level)),
                    level => (State::Moved, level),
                }
            }
        }
    };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Row {
        id: client,
        state,
        level,
        file: name.into_owned(),
    }
}

/// The entry in a file. Read only when the file is another one than last time: Claude Code's can be large.
fn known(client: Client, file: &Path) -> Result<Option<Server>, Broken> {
    type Seen = (SystemTime, u64, Result<Option<Server>, Broken>);
    static SEEN: Mutex<BTreeMap<PathBuf, Seen>> = Mutex::new(BTreeMap::new());
    // Before the file is read: a change made meanwhile then shows next time.
    let stamp = match fs::metadata(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        meta => meta.and_then(|m| Ok((m.modified()?, m.len()))),
    };
    let (time, size) = stamp.map_err(|_| Broken)?;
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, _, server)) = seen.get(file).filter(|s| (s.0, s.1) == (time, size)) {
        return server.clone();
    }
    // Being kept by another program is no lasting state, so it is not remembered.
    let bytes = file::read(file).map_err(|_| Broken)?;
    let server = file::text(bytes.as_deref()).and_then(|(_, text)| client.find(text));
    seen.insert(file.to_owned(), (time, size, server.clone()));
    server
}

/// Adds the launcher or brings its entry up to date. What to tell the player then.
pub fn add(ctx: &Ctx, ui: &dyn Ui, client: Client, level: Level) -> Done<Text> {
    let server = this_program(level)?;
    let had = put(&Places::of(&ctx.install), ui, client, &server)?;
    Ok(if had {
        text!("mcp.updated")
    } else {
        text!("mcp.added", client.name())
    })
}

/// Sets the level where this launcher is added.
pub fn set_level(ctx: &Ctx, ui: &dyn Ui, level: Level) -> Done<Option<Text>> {
    let places = Places::of(&ctx.install);
    let server = this_program(level)?;
    let program = Path::new(&server.command);
    let mut failed = vec![];
    let mut changed = false;
    for client in Client::ALL {
        let row = look(&places, client, program);
        if row.state != State::Added || row.level == Some(level) {
            continue;
        }
        match put(&places, ui, client, &server) {
            Ok(_) => changed = true,
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(lines)) => failed.extend(lines),
        }
    }
    if !failed.is_empty() {
        return Err(Stop::Failed(failed));
    }
    Ok(changed.then(|| text!("mcp.updated")))
}

pub fn remove(ctx: &Ctx, ui: &dyn Ui, client: Client) -> Done<Text> {
    cut(&Places::of(&ctx.install), ui, client)?;
    Ok(text!("mcp.removed", client.name()))
}

fn this_program(level: Level) -> Done<Server> {
    let program = std::env::current_exe()?;
    // Both files are UTF-8, so a name that is not cannot be in them.
    let program = program.to_str().ok_or_else(|| {
        let error = io::Error::from(io::ErrorKind::InvalidFilename);
        Stop::from(error)
    })?;
    Ok(Server::new(program, level))
}

/// Whether there was an entry of a launcher already.
fn put(places: &Places, ui: &dyn Ui, client: Client, server: &Server) -> Done<bool> {
    if !places.has(client) {
        return Err(text!("mcp.missing", client.name()).into());
    }
    let file = places.file(client);
    let now = file::read(&file).map_err(|e| not_done(client, &file, &e))?;
    let now = file::text(now.as_deref()).and_then(|(_, text)| client.find(text));
    let now = now.map_err(|Broken| broken(&file))?;
    let other = now.as_ref().is_some_and(|now| !now.is_ours());
    if other && !ui.confirm(vec![text!("mcp.replace", client.name())]) {
        return Err(Stop::Cancelled);
    }
    change(&file, ui, client, |text| {
        // It came while the launcher was at work, and nobody was asked about it.
        if !other && client.find(text)?.is_some_and(|now| !now.is_ours()) {
            return Ok(None);
        }
        let after = client.put(text, server)?;
        // A file in a form that nobody thought of is left as it is.
        let done = client.find(&after)?.as_ref() == Some(server);
        if done { Ok(Some(after)) } else { Err(Broken) }
    })?;
    Ok(now.is_some() && !other)
}

/// Takes out the entry if it is a launcher's.
fn cut(places: &Places, ui: &dyn Ui, client: Client) -> Done {
    change(&places.file(client), ui, client, |text| {
        match client.find(text)? {
            None => Ok(Some(text.to_owned())),
            Some(server) if !server.is_ours() => Ok(None),
            Some(_) => {
                let after = client.cut(text)?;
                let done = client.find(&after)?.is_none();
                if done { Ok(Some(after)) } else { Err(Broken) }
            }
        }
    })
}

/// Changes an assistant's file, starting again when somebody else changed it in between. `edit` returns the new text, or
/// `None` when the entry is not ours.
fn change(
    file: &Path,
    ui: &dyn Ui,
    client: Client,
    edit: impl Fn(&str) -> Result<Option<String>, Broken>,
) -> Done {
    let busy = || Stop::from(text!("mcp.busy", &file.display(), client.name()));
    let _lock = match client {
        Client::Claude => Some(file::Lock::take(file, ui, busy)?),
        // It has none.
        Client::Codex => None,
    };
    // A link stays a link: what it leads to is replaced.
    let target = &fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    for _ in 0..TRIES {
        ui.check()?;
        let before = file::read(target).map_err(|e| not_done(client, file, &e))?;
        let (mark, text) = file::text(before.as_deref()).map_err(|Broken| broken(file))?;
        let after = edit(text).map_err(|Broken| broken(file))?;
        let after = after.ok_or_else(|| text!("mcp.notOurs", client.name()))?;
        if after == text {
            return Ok(());
        }
        // Somebody protected it on purpose.
        if fs::metadata(target).is_ok_and(|meta| meta.permissions().readonly()) {
            return Err(text!("mcp.readOnly", &file.display()).into());
        }
        let after = [mark, after.as_bytes()].concat();
        match file::replace(target, before.as_deref(), &after) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            done => return done.map_err(|e| not_done(client, file, &e)),
        }
    }
    Err(busy())
}

fn broken(file: &Path) -> Stop {
    text!("mcp.broken", &file.display()).into()
}

fn not_done(client: Client, file: &Path, error: &io::Error) -> Stop {
    if is_busy(error) {
        text!("mcp.busy", &file.display(), client.name()).into()
    } else {
        text!("app.fileError", error).into()
    }
}
