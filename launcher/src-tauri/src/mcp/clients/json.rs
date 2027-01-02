//! The list in Claude Code's `.claude.json`. Only the text of the entry changes. Writing the whole file anew would round
//! large numbers and change how it is laid out.

use std::fmt;
use std::ops::Range;

use serde::Serialize;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::ser::{PrettyFormatter, Serializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use super::{Broken, NAME, Server, spliced};

const SERVERS: &str = "mcpServers";
const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];

pub fn find(text: &str) -> Result<Option<Server>, Broken> {
    let top = Object::top(text)?;
    let Some(servers) = servers(text, &top)? else {
        return Ok(None);
    };
    let Some(entry) = servers.get(NAME) else {
        return Ok(None);
    };
    let entry: Value = serde_json::from_str(&text[entry]).map_err(|_| Broken)?;
    let args = entry["args"].as_array().into_iter().flatten();
    Ok(Some(Server {
        command: entry["command"].as_str().unwrap_or_default().to_owned(),
        args: args.filter_map(Value::as_str).map(str::to_owned).collect(),
    }))
}

pub fn put(text: &str, server: &Server) -> Result<String, Broken> {
    let ours = find(text)?.is_some_and(|old| old.is_ours());
    let top = Object::top(text)?;
    let layout = Layout::of(text, &top);
    // As `claude mcp add` writes it.
    let mut entry = Map::from_iter([
        ("type".to_owned(), json!("stdio")),
        ("command".to_owned(), Value::Null),
        ("args".to_owned(), Value::Null),
        ("env".to_owned(), json!({})),
    ]);
    let old = servers(text, &top)?;
    let place = old.as_ref().and_then(|servers| servers.get(NAME));
    if let Some(place) = place.clone().filter(|_| ours) {
        entry = serde_json::from_str(&text[place]).map_err(|_| Broken)?;
    }
    entry.insert("command".to_owned(), json!(server.command));
    entry.insert("args".to_owned(), json!(server.args));
    let entry = Value::Object(entry);

    if let Some(place) = place {
        return Ok(spliced(text, place, &layout.write(&entry, 2)));
    }
    if let Some(servers) = old {
        return Ok(servers.with(text, 1, NAME, &entry, &layout));
    }
    let list = json!({ NAME: entry });
    Ok(match top.get(SERVERS) {
        // `null` is no list, for Claude Code too.
        Some(null) => spliced(text, null, &layout.write(&list, 1)),
        None => top.with(text, 0, SERVERS, &list, &layout),
    })
}

/// Also takes out the list when nothing else is in it: it was most likely made for this entry.
pub fn cut(text: &str) -> Result<String, Broken> {
    let top = Object::top(text)?;
    let servers = servers(text, &top)?.ok_or(Broken)?;
    if servers.members.len() == 1 {
        top.without(text, SERVERS)
    } else {
        servers.without(text, NAME)
    }
}

/// The list of servers, if there is one.
fn servers(text: &str, top: &Object) -> Result<Option<Object>, Broken> {
    let place = top
        .get(SERVERS)
        .filter(|place| &text[place.clone()] != "null");
    place.map(|place| Object::read(text, place)).transpose()
}

/// An object in the text: where it is, and where the values of its members are.
struct Object {
    place: Range<usize>,
    members: Vec<(String, Range<usize>)>,
}

impl Object {
    fn top(text: &str) -> Result<Self, Broken> {
        let start = text.len() - text.trim_start_matches(SPACE).len();
        // An empty file is broken too: Claude Code then offers its backup.
        Self::read(text, start..text.trim_end_matches(SPACE).len().max(start))
    }

    fn read(text: &str, place: Range<usize>) -> Result<Self, Broken> {
        let Members(members) = serde_json::from_str(&text[place.clone()]).map_err(|_| Broken)?;
        // The values are parts of `text` itself.
        let place_of = |value: &RawValue| {
            let start = value.get().as_ptr().addr() - text.as_ptr().addr();
            start..start + value.get().len()
        };
        let members = members.into_iter().map(|(name, v)| (name, place_of(v)));
        Ok(Self {
            place,
            members: members.collect(),
        })
    }

    /// Of a name that is there twice, the last one counts.
    fn index(&self, name: &str) -> Option<usize> {
        self.members.iter().rposition(|(own, _)| own == name)
    }

    fn get(&self, name: &str) -> Option<Range<usize>> {
        Some(self.members[self.index(name)?].1.clone())
    }

    /// The text with one more member at the end of this object, which is `depth` objects deep.
    fn with(&self, text: &str, depth: usize, name: &str, value: &Value, layout: &Layout) -> String {
        let line = layout.line(depth + 1);
        let gap = if layout.compact { "" } else { " " };
        let member = format!("{line}\"{name}\":{gap}{}", layout.write(value, depth + 1));
        match self.members.last() {
            Some((_, last)) => spliced(text, last.end..last.end, &format!(",{member}")),
            None => {
                let inside = self.place.start + 1..self.place.end - 1;
                spliced(text, inside, &(member + &layout.line(depth)))
            }
        }
    }

    /// The text without a member, its comma included.
    fn without(&self, text: &str, name: &str) -> Result<String, Broken> {
        let at = self.index(name).ok_or(Broken)?;
        let end = self.members[at].1.end;
        let place = if at > 0 {
            self.members[at - 1].1.end..end
        } else if self.members.len() > 1 {
            let skip = |from: usize, what: &[char]| {
                text.len() - text[from..].trim_start_matches(what).len()
            };
            skip(self.place.start + 1, &SPACE)..skip(skip(end, &SPACE) + 1, &SPACE)
        } else {
            self.place.start + 1..self.place.end - 1
        };
        Ok(spliced(text, place, ""))
    }
}

/// The members of an object in their order, with the text of their values.
struct Members<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Members<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct All;
        impl<'de> Visitor<'de> for All {
            type Value = Members<'de>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut members = vec![];
                while let Some(member) = map.next_entry()? {
                    members.push(member);
                }
                Ok(Members(members))
            }
        }
        deserializer.deserialize_map(All)
    }
}

/// How the file is laid out, so that the entry looks like the rest.
struct Layout {
    end: &'static str,
    indent: String,
    compact: bool,
}

impl Layout {
    fn of(text: &str, top: &Object) -> Self {
        let inside = &text[top.place.start + 1..];
        let space = &inside[..inside.len() - inside.trim_start_matches(SPACE).len()];
        let indent = space.rsplit_once('\n').filter(|_| !top.members.is_empty());
        Self {
            end: if text.contains("\r\n") { "\r\n" } else { "\n" },
            indent: indent.map_or("  ", |(_, indent)| indent).to_owned(),
            compact: indent.is_none() && !top.members.is_empty(),
        }
    }

    /// The end of a line and the start of the next, `depth` objects deep.
    fn line(&self, depth: usize) -> String {
        if self.compact {
            return String::new();
        }
        self.end.to_owned() + &self.indent.repeat(depth)
    }

    fn write(&self, value: &Value, depth: usize) -> String {
        if self.compact {
            return value.to_string();
        }
        let mut bytes = vec![];
        let format = PrettyFormatter::with_indent(self.indent.as_bytes());
        let written = value.serialize(&mut Serializer::with_formatter(&mut bytes, format));
        written.expect("plain data");
        // No text has a line end of its own in it: JSON writes that as \n.
        let text = String::from_utf8(bytes).expect("JSON is UTF-8");
        text.replace('\n', &self.line(depth))
    }
}
