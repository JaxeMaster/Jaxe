//! Texts for the window. The backend names a text by its key; the window has the languages. The English of a text is
//! also here, for the console and for files that are read by people who help.

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use regex::{Captures, Regex};
use serde::Serialize;

use crate::schema::schema;

/// A key of `src/locales/en.json` or `src/strings/*.json`, and what goes into its `{0}`, `{1}`, ...
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Text {
    pub key: String,
    pub args: Vec<Arg>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Arg {
    Plain(String),
    Text(Text),
}

impl From<Text> for Arg {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl<T: ToString + ?Sized> From<&T> for Arg {
    fn from(value: &T) -> Self {
        Self::Plain(value.to_string())
    }
}

/// A key, then `&value` or another text for each place in it. tests/texts.test.mjs checks that every key exists.
#[macro_export]
macro_rules! text {
    ($key:literal $(, $arg:expr)* $(,)?) => {
        $crate::text::Text { key: $key.to_owned(), args: vec![$($crate::text::Arg::from($arg)),*] }
    };
}

macro_rules! english_files {
    ($($name:literal),* $(,)?) => {
        [$(include_str!(concat!("../../src/", $name, ".json"))),*]
    };
}

macro_rules! locales {
    ($code:expr, $($name:literal),* $(,)?) => {
        match $code {
            $($name => Some(include_str!(concat!("../../src/locales/", $name, ".json"))),)*
            _ => None,
        }
    };
}

/// The texts of a language other than English.
fn locale(code: &str) -> Option<&'static str> {
    locales!(
        code, "de", "es", "fr", "ja", "ko", "pt", "ru", "tr", "zhs", "zht"
    )
}

/// What the PowerShell launcher has in English only, and this launcher's own texts, in the languages that have them.
fn translations(code: &str) -> Option<&'static str> {
    match code {
        "de" => Some(include_str!("../../src/translations/de.json")),
        "es" => Some(include_str!("../../src/translations/es.json")),
        "fr" => Some(include_str!("../../src/translations/fr.json")),
        "ja" => Some(include_str!("../../src/translations/ja.json")),
        "ko" => Some(include_str!("../../src/translations/ko.json")),
        "pt" => Some(include_str!("../../src/translations/pt.json")),
        "ru" => Some(include_str!("../../src/translations/ru.json")),
        "tr" => Some(include_str!("../../src/translations/tr.json")),
        "zhs" => Some(include_str!("../../src/translations/zhs.json")),
        "zht" => Some(include_str!("../../src/translations/zht.json")),
        _ => None,
    }
}

/// Every English text by its key in lower case.
fn english() -> &'static HashMap<String, String> {
    static ENGLISH: OnceLock<HashMap<String, String>> = OnceLock::new();
    ENGLISH.get_or_init(|| {
        let files = english_files![
            "locales/en",
            "strings/app",
            "strings/hardware",
            "strings/launch",
            "strings/start",
            "strings/play",
            "strings/fixes",
            "strings/addons",
            "strings/neural",
            "strings/saves",
            "strings/shaders",
            "strings/transfer",
            "strings/controls",
            "strings/updates",
            "strings/tune",
            "strings/reports",
            "strings/themes",
            "strings/mcp",
        ];
        files.iter().copied().flat_map(read).collect()
    })
}

/// The texts of a file by their keys in lower case.
fn read(file: &str) -> impl Iterator<Item = (String, String)> {
    let texts: HashMap<String, String> = serde_json::from_str(file).expect("a file of texts");
    texts
        .into_iter()
        .map(|(key, text)| (key.to_lowercase(), text))
}

impl Text {
    /// Whether there is such a text.
    pub fn exists(&self) -> bool {
        english().contains_key(&self.key.to_lowercase())
    }

    pub fn english(&self) -> String {
        self.with(&HashMap::new())
    }

    /// In a language by the name `jaxe.ini` has for it, with English for what that has not. For the system's dialogs.
    pub fn in_language(&self, name: &str) -> String {
        let mut languages = schema().languages.iter();
        let code = languages.find(|language| language.name.eq_ignore_ascii_case(name));
        let files = code.map(|language| [translations(&language.code), locale(&language.code)]);
        let files = files.into_iter().flatten().flatten();
        let texts: HashMap<String, String> = files.flat_map(read).collect();
        self.with(&texts)
    }

    /// Some texts of the PowerShell launcher have a format in a place, `{0:F1}`. The values already have it.
    fn with(&self, texts: &HashMap<String, String>) -> String {
        static PLACE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\{([0-9]+)(?::[^}]*)?\}").expect("a valid pattern"));
        let key = self.key.to_lowercase();
        let text = texts.get(&key).or_else(|| english().get(&key));
        let value =
            |place: &Captures| match place[1].parse().ok().and_then(|i: usize| self.args.get(i)) {
                Some(Arg::Plain(value)) => value.clone(),
                Some(Arg::Text(text)) => text.with(texts),
                None => place[0].to_owned(),
            };
        PLACE
            .replace_all(text.unwrap_or(&self.key), value)
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_language_has_its_texts_and_english_for_the_rest() {
        for language in &super::schema().languages {
            let name = &language.name;
            let folder = text!("msg.pickCache", &"D").in_language(name);
            let is_english = folder == text!("msg.pickCache", &"D").english();
            assert_eq!(is_english, name == "English", "{name}");
            assert!(folder.contains('D') && !folder.contains("{0}"), "{folder}");
            assert_eq!(text!("app.ok").in_language(name), "OK");
        }
        assert_eq!(text!("ui.btn.no").in_language("Klingon"), "No");
        // A text of this launcher's own.
        let retry = text!("app.retry");
        assert_eq!(retry.in_language("deutsch"), "Erneut versuchen");
        assert_eq!(retry.in_language("Türkçe"), retry.english());
    }

    #[test]
    fn a_text_has_its_english_with_the_values_filled_in() {
        assert_eq!(text!("ui.btn.Yes").english(), "Yes");
        let text = text!("app.outside", text!("ui.btn.no"));
        assert_eq!(text.english(), "Changed outside this window: No");
        assert!(text.exists() && !text!("no.such.text").exists());
        assert_eq!(text!("no.such.text").english(), "no.such.text");
        let text = text!("msg.commitSample", "{1:F1}", &2.5);
        assert_eq!(
            text.english(),
            "System commit near the refusal was {1:F1} of 2.5 MiB."
        );
        assert_eq!(
            serde_json::to_string(&text!("a", &3, text!("b"))).unwrap(),
            r#"{"key":"a","args":["3",{"key":"b","args":[]}]}"#
        );
    }
}
