//! What a theme can set, from `schema/theme.json`: the one list for the window, this check and the editor.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use super::values;
use crate::text;
use crate::text::Text;

#[derive(Deserialize)]
pub struct Catalog {
    pub groups: Vec<Group>,
}

#[derive(Deserialize)]
pub struct Group {
    pub id: String,
    pub tokens: Vec<Token>,
}

#[derive(Deserialize)]
pub struct Token {
    pub id: String,
    /// The CSS variable it sets, if it does not set an attribute.
    pub var: Option<String>,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Color,
    Number { min: f64, max: f64 },
    Choice { choices: Vec<String> },
    Font,
    Gradient,
    Image,
}

pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../schema/theme.json"))
            .expect("schema/theme.json has groups of tokens")
    })
}

impl Catalog {
    /// Every token with its group, in their order.
    pub fn tokens(&self) -> impl Iterator<Item = (&str, &Token)> {
        self.groups.iter().flat_map(|group| {
            let tokens = group.tokens.iter();
            tokens.map(move |token| (group.id.as_str(), token))
        })
    }
}

impl Kind {
    /// `None` when the value fits. Otherwise what is wrong with it; `at` is its place in the file, `colors.bg`.
    pub fn problem(&self, at: &str, value: &Value) -> Option<Text> {
        let text = value.as_str();
        match self {
            Self::Color => {
                let fits = text.is_some_and(values::is_color);
                (!fits).then(|| text!("themes.wrong.color", at))
            }
            Self::Number { min, max } => {
                let fits = value.as_f64().is_some_and(|n| (*min..=*max).contains(&n));
                (!fits).then(|| text!("themes.wrong.number", at, min, max))
            }
            Self::Choice { choices } => {
                let fits = text.is_some_and(|text| choices.iter().any(|c| c == text));
                (!fits).then(|| text!("themes.wrong.choice", at, &choices.join(", ")))
            }
            Self::Font => {
                let fits = text.is_some_and(values::is_font);
                (!fits).then(|| text!("themes.wrong.font", at))
            }
            Self::Gradient => {
                let fits = text.is_some_and(values::is_gradient);
                (!fits).then(|| text!("themes.wrong.gradient", at))
            }
            Self::Image => {
                let problem = text.map_or(Some(values::Picture::Other), values::image_problem);
                problem.map(|problem| match problem {
                    values::Picture::Other => text!("themes.wrong.image", at),
                    values::Picture::Large => text!("themes.wrong.imageLarge", at),
                })
            }
        }
    }
}
