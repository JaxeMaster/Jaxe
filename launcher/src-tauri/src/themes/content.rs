//! A theme's content: what of a file is used, and how changes get into a file without losing the rest of it.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::catalog::catalog;
use super::css;
use super::values::contrast;
use crate::schema::{self, schema};
use crate::text;
use crate::text::Text;

/// Characters of a name, and of the one who made it.
const LONGEST_NAME: usize = 60;
const SCHEMA: &str =
    "https://raw.githubusercontent.com/JaxeMaster/Jaxe/main/launcher/schema/theme.schema.json";
/// How well a text has to stand out for the player to find their way, as WCAG counts. The editor and THEMES.md ask for
/// 4.5; this is only for a theme that shows next to nothing.
const LEAST_CONTRAST: f64 = 2.5;
/// The group of the catalogue that can put parts of the window elsewhere.
const LAYOUT: &str = "layout";

/// A theme as the window gets it: only what the catalogue knows, with values that fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub author: String,
    /// One of the built-in themes, spelled as they are.
    pub base: String,
    /// All of it, `name` and `base` included.
    pub all: Map<String, Value>,
    /// What was left out, and why.
    pub notes: Vec<Text>,
}

/// Reads a theme. `Err` when nothing of it may be used. `file` names one that has no name.
pub fn check(doc: &Value, file: &str) -> Result<Theme, Text> {
    let doc = doc.as_object().ok_or_else(|| text!("themes.noObject"))?;
    let mut notes = vec![];
    let mut text = |key: &str, value: Option<&Value>| match value {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            notes.push(text!("themes.wrong.text", key));
            String::new()
        }
    };
    let name = tidy_name(&text("name", doc.get("name")));
    let author = tidy_name(&text("author", doc.get("author"))).unwrap_or_default();
    let base = text("base", doc.get("base"));
    let own_css = text("css", doc.get("css"));
    if let Some(problem) = css::problem(&own_css) {
        return Err(problem);
    }
    if name.is_none() {
        notes.push(text!("themes.noName"));
    }
    let name = name
        .or_else(|| tidy_name(file))
        .unwrap_or_else(|| "?".to_owned());
    let known = built_in(&base);
    if known.is_none() && !base.is_empty() {
        notes.push(text!("themes.wrong.base", &names()));
    }
    let base = known.or_else(|| built_in("Red"));
    let base = base.map_or("", |theme| theme.name.as_str());

    let mut all = Map::new();
    all.insert("name".to_owned(), name.clone().into());
    if !author.is_empty() {
        all.insert("author".to_owned(), author.clone().into());
    }
    all.insert("base".to_owned(), base.into());
    for group in &catalog().groups {
        let Some(values) = doc.get(&group.id) else {
            continue;
        };
        let Some(values) = values.as_object() else {
            notes.push(text!("themes.wrong.group", &group.id));
            continue;
        };
        let mut fitting = Map::new();
        for token in &group.tokens {
            // "none" is how a style sheet says that there is no picture.
            let value = values.get(&token.id).filter(|v| v.as_str() != Some("none"));
            let Some(value) = value else { continue };
            let at = format!("{}.{}", group.id, token.id);
            match token.kind.problem(&at, value) {
                Some(problem) => notes.push(problem),
                None => drop(fitting.insert(token.id.clone(), value.clone())),
            }
        }
        if !fitting.is_empty() {
            all.insert(group.id.clone(), fitting.into());
        }
    }
    if !own_css.trim().is_empty() {
        all.insert("css".to_owned(), own_css.into());
    }
    Ok(Theme {
        name,
        author,
        base: base.to_owned(),
        all,
        notes,
    })
}

impl Theme {
    pub fn has_css(&self) -> bool {
        self.all.contains_key("css")
    }

    /// A color it sets itself, by the CSS variable.
    pub fn color(&self, var: &str) -> Option<&str> {
        let mut tokens = catalog().tokens();
        let (group, token) = tokens.find(|(_, token)| token.var.as_deref() == Some(var))?;
        self.all.get(group)?.get(&token.id)?.as_str()
    }

    /// Whether the text can be told from the page and from the cards on it.
    fn can_be_read(&self) -> bool {
        let Some(built_in) = built_in(&self.base) else {
            return false;
        };
        let colors = &built_in.colors;
        let own = |var, base| self.color(var).unwrap_or(base);
        let text = own("--text", &colors.text);
        let page = own("--bg", &colors.bg);
        let card = own("--surface", &colors.surface);
        contrast(text, &[page]) >= LEAST_CONTRAST && contrast(text, &[page, card]) >= LEAST_CONTRAST
    }

    /// Stands for what could make the window unusable: `css`, the layout, and a text nobody can read. Empty without
    /// any of them.
    pub fn risk(&self) -> String {
        let mut parts = vec![self.all.get("css"), self.all.get(LAYOUT)];
        if !self.can_be_read() {
            parts.push(self.all.get("colors"));
        }
        if parts == [None, None] {
            return String::new();
        }
        // Tokens are in the catalogue's order, so the same layout always reads the same.
        let text = serde_json::to_string(&parts).unwrap_or_default();
        let hash = Sha256::digest(text.as_bytes());
        hash.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// A built-in theme by its name in any case.
fn built_in(name: &str) -> Option<&'static schema::Theme> {
    let mut themes = schema().themes.iter();
    themes.find(|theme| theme.name.eq_ignore_ascii_case(name.trim()))
}

fn names() -> String {
    let names: Vec<_> = schema().themes.iter().map(|t| t.name.as_str()).collect();
    names.join(", ")
}

/// A name on one line, without signs that cannot be seen or that turn the text around them.
pub fn tidy_name(name: &str) -> Option<String> {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let plain: String = name
        .chars()
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let words: Vec<_> = plain.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(LONGEST_NAME).collect();
    (!name.is_empty()).then(|| name.trim_end().to_owned())
}

/// The parts of a theme that are saved one by one, as `name` or `colors.bg`.
fn parts() -> Vec<(Option<&'static str>, &'static str)> {
    let tokens = catalog().tokens();
    let tokens = tokens.map(|(group, token)| (Some(group), token.id.as_str()));
    let fields = ["name", "author", "base"].map(|field| (None, field));
    fields
        .into_iter()
        .chain(tokens)
        .chain([(None, "css")])
        .collect()
}

fn get<'a>(doc: &'a Map<String, Value>, (group, id): (Option<&str>, &str)) -> Option<&'a Value> {
    match group {
        None => doc.get(id),
        Some(group) => doc.get(group)?.as_object()?.get(id),
    }
}

fn set(doc: &mut Map<String, Value>, (group, id): (Option<&str>, &str), value: Option<&Value>) {
    let Some(group) = group else {
        match value {
            Some(value) => drop(doc.insert(id.to_owned(), value.clone())),
            None => drop(doc.shift_remove(id)),
        }
        return;
    };
    let Some(value) = value else {
        if let Some(Value::Object(values)) = doc.get_mut(group) {
            values.shift_remove(id);
            if values.is_empty() {
                doc.shift_remove(group);
            }
        }
        return;
    };
    let values = doc.entry(group).or_insert_with(|| Map::new().into());
    if !values.is_object() {
        *values = Map::new().into();
    }
    if let Value::Object(values) = values {
        values.insert(id.to_owned(), value.clone());
    }
}

/// Whether two values are the same. JSON has more than one way to write a number, and the window makes 14 of 14.0.
fn is_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    let number = |value: Option<&Value>| value.and_then(Value::as_f64);
    a == b || number(a).is_some() && number(a) == number(b)
}

/// Puts the changes from `was` to `now` into a file's content, and leaves the rest of it as it is: what this version
/// does not know, and what somebody else changed meanwhile. Returns the parts both changed, each in its own way; the
/// file then has those of `now`.
pub fn merge(
    doc: &mut Map<String, Value>,
    file: &Theme,
    was: &Map<String, Value>,
    now: &Map<String, Value>,
) -> Vec<String> {
    let mut clash = vec![];
    for part in parts() {
        let [before, after, there] = [was, now, &file.all].map(|content| get(content, part));
        if is_equal(before, after) || is_equal(there, after) {
            continue;
        }
        if !is_equal(there, before) {
            let (group, id) = part;
            clash.push(group.map_or_else(|| id.to_owned(), |group| format!("{group}.{id}")));
        }
        set(doc, part, after);
    }
    clash
}

/// A file's content for a theme that has none yet.
pub fn fresh(theme: &Theme) -> Map<String, Value> {
    let mut doc = Map::new();
    doc.insert("$schema".to_owned(), SCHEMA.into());
    doc.extend(theme.all.clone());
    doc
}

pub fn write(doc: &Map<String, Value>) -> Vec<u8> {
    let mut text = serde_json::to_vec_pretty(doc).unwrap_or_default();
    text.push(b'\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn theme(doc: Value) -> Theme {
        check(&doc, "file").unwrap()
    }

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn only_values_that_fit_are_used_and_each_other_one_is_named() {
        let theme = theme(json!({
            "name": " Neon\n Harbour ",
            "base": "midnight",
            "colors": { "bg": "#0b1020", "accent": "blue", "text": 7, "later": "#fff" },
            "shape": { "cardRadius": 41, "controlRadius": 0, "smallRadius": "5" },
            "layout": { "sidebar": "Right", "density": "roomy" },
            "background": { "image": "https://example.com/x.png", "gradient": "none" },
            "motion": [1],
            "future": { "a": 1 },
        }));
        assert_eq!(theme.name, "Neon Harbour");
        assert_eq!(
            Value::from(theme.all),
            json!({
                "name": "Neon Harbour",
                "base": "Midnight",
                "colors": { "bg": "#0b1020" },
                "shape": { "controlRadius": 0 },
                "layout": { "density": "roomy" },
            })
        );
        let notes: Vec<_> = theme.notes.iter().map(Text::english).collect();
        let named = [
            "colors.text",
            "colors.accent",
            "background.image",
            "shape.smallRadius",
            "shape.cardRadius",
            "layout.sidebar",
            "motion",
        ];
        assert_eq!(notes.len(), named.len(), "{notes:?}");
        for name in named {
            assert!(
                notes.iter().any(|note| note.contains(name)),
                "{name}: {notes:?}"
            );
        }
    }

    #[test]
    fn a_theme_without_name_or_with_an_unknown_base_can_be_used() {
        let theme = theme(json!({ "base": "Neon" }));
        assert_eq!((theme.name.as_str(), theme.base.as_str()), ("file", "Red"));
        assert_eq!(theme.notes.len(), 2);
        assert_eq!(
            check(&json!({ "name": "\u{202e}\u{200b}" }), "x")
                .unwrap()
                .name,
            "x"
        );
        assert_eq!(tidy_name(&"é".repeat(100)).unwrap().chars().count(), 60);
        for other in [json!([]), json!("x"), json!(null)] {
            assert!(check(&other, "x").is_err());
        }
        assert!(check(&json!({ "name": "x", "css": "@import 'y'" }), "x").is_err());
    }

    #[test]
    fn only_css_and_layout_are_a_risk() {
        assert_eq!(
            theme(json!({ "colors": { "bg": "#000" }, "css": " " })).risk(),
            ""
        );
        let one = theme(json!({ "layout": { "sidebar": "right", "dock": "top" } })).risk();
        let same = theme(json!({ "layout": { "dock": "top", "sidebar": "right" }, "name": "x" }));
        assert!(!one.is_empty() && one == same.risk());
        assert_ne!(one, theme(json!({ "layout": { "dock": "top" } })).risk());
        assert_ne!(one, theme(json!({ "css": "a{}" })).risk());
    }

    #[test]
    fn saving_keeps_what_others_put_into_the_file() {
        let was =
            theme(json!({ "name": "A", "colors": { "bg": "#000000", "text": "#ffffff" } })).all;
        let now = theme(json!({ "name": "A", "colors": { "bg": "#111111" }, "css": "a{}" })).all;
        // Meanwhile: another color, a value that does not fit, and things of a later version.
        let mut doc = object(json!({
            "$schema": "x", "name": "A", "later": [1],
            "colors": { "later": true, "bg": "#000000", "text": "#ffffff", "accent": "#123456", "line": "?" },
        }));
        let file = check(&doc.clone().into(), "x").unwrap();
        assert!(merge(&mut doc, &file, &was, &now).is_empty());
        assert_eq!(
            Value::from(doc),
            json!({
                "$schema": "x", "name": "A", "later": [1],
                "colors": { "later": true, "bg": "#111111", "accent": "#123456", "line": "?" },
                "css": "a{}",
            })
        );
    }

    #[test]
    fn the_same_part_changed_twice_is_a_clash_unless_both_agree() {
        let was = theme(json!({ "name": "A", "css": "a{}", "colors": { "bg": "#000000" } })).all;
        let now = theme(json!({ "name": "A", "css": "b{}", "colors": { "bg": "#111111" } })).all;
        let mut doc = object(json!({ "name": "A", "css": "c{}", "colors": { "bg": "#111111" } }));
        let file = check(&doc.clone().into(), "x").unwrap();
        assert_eq!(merge(&mut doc, &file, &was, &now), ["css"]);
        assert_eq!(doc["css"], "b{}");
    }
}
