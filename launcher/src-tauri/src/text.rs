//! Texts for the window. The backend names a text by its key; the window has the languages. The English of a text is
//! also here, for the console and for files that are read by people who help.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;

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
            "strings/updates",
            "strings/tune",
            "strings/reports",
        ];
        files
            .iter()
            .flat_map(|file| {
                serde_json::from_str::<HashMap<String, String>>(file).expect("a file of texts")
            })
            .map(|(key, text)| (key.to_lowercase(), text))
            .collect()
    })
}

impl Text {
    /// Whether there is such a text.
    pub fn exists(&self) -> bool {
        english().contains_key(&self.key.to_lowercase())
    }

    pub fn english(&self) -> String {
        let mut text = english()
            .get(&self.key.to_lowercase())
            .cloned()
            .unwrap_or_else(|| self.key.clone());
        for (i, arg) in self.args.iter().enumerate() {
            let value = match arg {
                Arg::Plain(value) => value.clone(),
                Arg::Text(text) => text.english(),
            };
            text = text.replace(&format!("{{{i}}}"), &value);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_has_its_english_with_the_values_filled_in() {
        assert_eq!(text!("ui.btn.Yes").english(), "Yes");
        let text = text!("app.outside", text!("ui.btn.no"));
        assert_eq!(text.english(), "Changed outside this window: No");
        assert!(text.exists() && !text!("no.such.text").exists());
        assert_eq!(text!("no.such.text").english(), "no.such.text");
        assert_eq!(
            serde_json::to_string(&text!("a", &3, text!("b"))).unwrap(),
            r#"{"key":"a","args":["3",{"key":"b","args":[]}]}"#
        );
    }
}
