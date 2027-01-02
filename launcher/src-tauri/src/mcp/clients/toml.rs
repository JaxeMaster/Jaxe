//! The list in Codex's `config.toml`. `toml_edit` only tells where things are, and only the text of the entry changes:
//! writing the file with it would move dotted keys that belong together, and change some spaces and line ends.

use std::cmp::Reverse;
use std::ops::Range;

use toml_edit::{Array, Document, InlineTable, Item, Key, TableLike, Value};

use super::{Broken, NAME, Server, spliced};

const SERVERS: &str = "mcp_servers";

pub fn find(text: &str) -> Result<Option<Server>, Broken> {
    let doc = read(text)?;
    let Some(servers) = doc.as_table().get(SERVERS) else {
        return Ok(None);
    };
    let servers = servers.as_table_like().ok_or(Broken)?;
    let Some(entry) = servers.get(NAME) else {
        return Ok(None);
    };
    let get = |key| entry.as_table_like().and_then(|table| table.get(key));
    let args = get("args").and_then(Item::as_array).into_iter().flatten();
    Ok(Some(Server {
        command: get("command")
            .and_then(Item::as_str)
            .unwrap_or_default()
            .to_owned(),
        args: args.filter_map(Value::as_str).map(str::to_owned).collect(),
    }))
}

pub fn put(text: &str, server: &Server) -> Result<String, Broken> {
    let command = Value::from(&server.command).to_string();
    let args = Value::from(Array::from_iter(&server.args)).to_string();
    match find(text)? {
        None => add(text, &command, &args),
        Some(old) if old.is_ours() => update(text, &command, &args),
        Some(_) => add(&cut(text)?, &command, &args),
    }
}

/// At the end of the file, so that nothing comes between a table and the remarks below it.
fn add(text: &str, command: &str, args: &str) -> Result<String, Broken> {
    let doc = read(text)?;
    if let Some(Item::Value(servers)) = doc.as_table().get(SERVERS) {
        let list = servers.as_inline_table().ok_or(Broken)?;
        let entry = format!("{NAME} = {{ command = {command}, args = {args} }}");
        return Ok(if let Some(last) = members(list)?.last() {
            spliced(text, last.end..last.end, &format!(", {entry}"))
        } else {
            let place = servers.span().ok_or(Broken)?;
            let inside = place.start + 1..place.end - 1;
            spliced(text, inside, &format!(" {entry} "))
        });
    }
    let table = format!("[{SERVERS}.{NAME}]\ncommand = {command}\nargs = {args}");
    let table = if text.is_empty() {
        table + "\n"
    } else if text.ends_with('\n') {
        format!("\n{table}\n")
    } else {
        format!("\n\n{table}")
    };
    let table = if text.contains("\r\n") {
        table.replace('\n', "\r\n")
    } else {
        table
    };
    Ok(text.to_owned() + &table)
}

fn update(text: &str, command: &str, args: &str) -> Result<String, Broken> {
    let doc = read(text)?;
    let servers = doc.as_table().get(SERVERS).and_then(Item::as_table_like);
    let entry = servers.and_then(|servers| servers.get(NAME)?.as_table_like());
    let entry = entry.ok_or(Broken)?;
    let place = |key| entry.get(key).and_then(Item::span).ok_or(Broken);
    let mut values = [(place("command")?, command), (place("args")?, args)];
    // The last one first: the places before it stay right.
    values.sort_by_key(|(place, _)| Reverse(place.start));
    let put = |text: String, (place, new)| spliced(&text, place, new);
    Ok(values.into_iter().fold(text.to_owned(), put))
}

pub fn cut(text: &str) -> Result<String, Broken> {
    let doc = read(text)?;
    let servers = doc.as_table().get(SERVERS).ok_or(Broken)?;
    if let Item::Value(servers) = servers {
        let list = servers.as_inline_table().ok_or(Broken)?;
        let at = list.iter().position(|(name, _)| name == NAME);
        let (at, all) = (at.ok_or(Broken)?, members(list)?);
        let place = if at > 0 {
            all[at - 1].end..all[at].end
        } else if let Some(next) = all.get(1) {
            all[0].start..next.start
        } else {
            let place = servers.span().ok_or(Broken)?;
            place.start + 1..place.end - 1
        };
        return Ok(spliced(text, place, ""));
    }
    let servers = servers.as_table_like().ok_or(Broken)?;
    let mut parts = vec![];
    collect(servers, NAME, &mut parts);
    parts.sort_by_key(|part| Reverse(part.start));
    let mut after = text.to_owned();
    for part in &parts {
        let start = text[..part.start].rfind('\n').map_or(0, |end| end + 1);
        let end = text[part.end..].find('\n');
        let end = end.map_or(text.len(), |end| part.end + end + 1);
        // The empty line above a table goes with it.
        let header = text[part.clone()].starts_with('[');
        let above = header.then_some(&text[..start]);
        let above = above.and_then(without_line_end);
        let above = above.filter(|above| above.is_empty() || above.ends_with('\n'));
        after.replace_range(above.map_or(start, str::len)..end, "");
    }
    // The file's last line had no end, so the one that is last now gets none either.
    if !text.ends_with('\n') {
        after.truncate(without_line_end(&after).map_or(after.len(), str::len));
    }
    Ok(after)
}

fn without_line_end(text: &str) -> Option<&str> {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
}

/// Where the headers and the values of a member are, whichever way it is written. Each has its lines for itself.
fn collect(table: &dyn TableLike, name: &str, parts: &mut Vec<Range<usize>>) {
    let Some((key, item)) = table.get_key_value(name) else {
        return;
    };
    let mut inside = |table: &toml_edit::Table| {
        // One that is there only through its members has no header.
        parts.extend(table.span().filter(|_| !table.is_implicit()));
        for (name, _) in table {
            collect(table, name, parts);
        }
    };
    match item {
        Item::None => {}
        Item::Value(_) => parts.extend(member(key, item)),
        Item::Table(table) => inside(table),
        Item::ArrayOfTables(tables) => tables.iter().for_each(inside),
    }
}

fn member(key: &Key, item: &Item) -> Option<Range<usize>> {
    Some(key.span()?.start..item.span()?.end)
}

/// Where the members of an inline table are, each from its name to the end of its value.
fn members(list: &InlineTable) -> Result<Vec<Range<usize>>, Broken> {
    let all = list.iter().map(|(name, _)| {
        let (key, item) = list.get_key_value(name)?;
        member(key, item)
    });
    all.collect::<Option<_>>().ok_or(Broken)
}

fn read(text: &str) -> Result<Document<&str>, Broken> {
    Document::parse(text).map_err(|_| Broken)
}
