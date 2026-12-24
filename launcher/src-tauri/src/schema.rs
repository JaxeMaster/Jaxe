//! What the launcher knows about its settings: `schema/settings.json`, made from `release/jaxe.ps1` by `pnpm sync`, and
//! `schema/ported.json`, the pages this launcher can already edit. The window reads the same two files.

use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Deserialize)]
pub struct Schema {
    /// Every key of `jaxe.ini` with its default, in the order `Save-Settings` writes them.
    pub defaults: Vec<(String, String)>,
    /// The choices of the Resolution row that are saved under `Ultrawide`.
    pub ultrawide: Vec<String>,
    pub themes: Vec<Theme>,
    pub languages: Vec<Language>,
    pages: Vec<Page>,
    /// The community server's address.
    pub community: String,
}

#[derive(Deserialize)]
pub struct Theme {
    pub name: String,
    pub colors: Colors,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Colors {
    pub bg: String,
}

#[derive(Deserialize)]
pub struct Language {
    pub name: String,
}

#[derive(Deserialize)]
struct Page {
    key: String,
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    key: String,
    choices: Vec<String>,
}

#[derive(Deserialize)]
struct Ported {
    pages: Vec<String>,
    rows: Vec<String>,
}

/// Longest text accepted for Advanced switches. Windows allows 32,767 characters for a whole environment.
const LONGEST_SWITCHES: usize = 16_000;

pub fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("../../schema/settings.json"))
            .expect("schema/settings.json is made by pnpm sync")
    })
}

fn ported() -> &'static Ported {
    static PORTED: OnceLock<Ported> = OnceLock::new();
    PORTED.get_or_init(|| {
        serde_json::from_str(include_str!("../../schema/ported.json"))
            .expect("schema/ported.json names pages and rows")
    })
}

impl Schema {
    fn rows(&self) -> impl Iterator<Item = (&Page, &Row)> {
        self.pages.iter().flat_map(|page| {
            page.sections
                .iter()
                .flat_map(move |s| s.rows.iter().map(move |r| (page, r)))
        })
    }

    /// The keys the window gets to see: those with a row, and the few others it shows. A list of what is allowed,
    /// so the tester key, paths and whatever a later version adds never reach the web view by themselves.
    pub fn visible(&self) -> impl Iterator<Item = &str> {
        self.rows()
            .map(|(_, row)| row.key.as_str())
            .chain(ported().rows.iter().map(String::as_str))
    }

    /// The value to save when the window may set `key` to `value`: a key of a ported page and one of its choices.
    pub fn accept(&self, key: &str, value: &str) -> Option<String> {
        let row = self
            .rows()
            .find(|(page, row)| row.key == key && ported().pages.contains(&page.key))
            .map(|(_, row)| row);
        if row.is_none() && !ported().rows.iter().any(|k| k == key) {
            return None;
        }
        let listed = |choices: &[String]| choices.iter().any(|c| c == value);
        let ok = match key {
            "Extra" => return accept_switches(value),
            "CheckUpdatesOnPlay" => matches!(value, "On" | "Off"),
            "Ultrawide" => listed(&self.ultrawide),
            "Language" => self.languages.iter().any(|l| l.name == value),
            // The row also offers the ultrawide sizes, which belong under their own key.
            "Resolution" => row.is_some_and(|r| listed(&r.choices)) && !listed(&self.ultrawide),
            // An amount set by hand stays available beside the listed ones.
            "StreamBudget" => row.is_some_and(|r| listed(&r.choices)) || is_megabytes(value),
            _ => row.is_some_and(|r| listed(&r.choices)),
        };
        ok.then(|| value.to_owned())
    }
}

fn is_megabytes(value: &str) -> bool {
    value.strip_suffix(" MB").is_some_and(|n| {
        n.len() <= 6
            && !n.starts_with('0')
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

fn accept_switches(value: &str) -> Option<String> {
    let plain = value.len() <= LONGEST_SWITCHES && !value.chars().any(char::is_control);
    plain.then(|| user_switches(value).trim().to_owned())
}

/// `Get-UserSwitches`: Advanced switches without empty entries and without the scripted input a Tune run leaves
/// behind when it ends early, which would press buttons by itself in play.
pub fn user_switches(value: &str) -> String {
    let scripted = |entry: &str| {
        entry
            .trim_start()
            .get(..18)
            .is_some_and(|start| start.eq_ignore_ascii_case("JAXE_INPUT_SCRIPT="))
    };
    value
        .split(';')
        .filter(|e| !e.is_empty() && !scripted(e))
        .collect::<Vec<_>>()
        .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_never_sees_private_keys() {
        let visible: Vec<&str> = schema().visible().collect();
        for key in [
            "TesterKey",
            "TesterName",
            "GameDir",
            "CacheDir",
            "FlickerSaved",
            "CrashSeen",
        ] {
            assert!(!visible.contains(&key), "{key}");
            assert_eq!(schema().accept(key, "x"), None, "{key}");
        }
        assert!(visible.contains(&"Theme") && visible.contains(&"Ultrawide"));
    }

    #[test]
    fn only_choices_of_ported_pages_are_accepted() {
        let accept = |k, v| schema().accept(k, v);
        assert_eq!(accept("Upscaler", "XeSS").as_deref(), Some("XeSS"));
        assert_eq!(accept("Upscaler", "xess"), None);
        assert_eq!(accept("Upscaler", "DLSS"), None);
        assert_eq!(accept("Language", "日本語").as_deref(), Some("日本語"));
        assert_eq!(accept("Language", "日本語 (Japanese)"), None);
        assert_eq!(accept("CheckUpdatesOnPlay", "On").as_deref(), Some("On"));
        // A page that is not ported yet, and a key there is not.
        assert_eq!(accept("DrawDistance", "75%"), None);
        assert_eq!(accept("Nonsense", "On"), None);
    }

    #[test]
    fn ultrawide_sizes_are_only_accepted_under_their_own_key() {
        let wide = "3440x1440 (21:9)";
        assert_eq!(schema().accept("Resolution", wide), None);
        assert_eq!(schema().accept("Ultrawide", wide).as_deref(), Some(wide));
        assert_eq!(
            schema().accept("Resolution", "1440p").as_deref(),
            Some("1440p")
        );
    }

    #[test]
    fn a_hand_set_streaming_budget_is_accepted_in_megabytes() {
        let accept = |v| schema().accept("StreamBudget", v).is_some();
        assert!(accept("1650 MB") && accept("Auto") && accept("Game's own (6236 MB)"));
        for bad in ["0 MB", "1650", "-1 MB", "1650 MB;X=1", " MB", "9999999 MB"] {
            assert!(!accept(bad), "{bad}");
        }
    }

    #[test]
    fn advanced_switches_stay_one_line_without_scripted_input() {
        let accept = |v| schema().accept("Extra", v);
        assert_eq!(
            accept(" JAXE_A=1;;jaxe_input_script=a;JAXE_B=2 ").as_deref(),
            Some("JAXE_A=1;JAXE_B=2")
        );
        assert_eq!(accept("JAXE_A=1\r\nTesterKey=x"), None);
        assert_eq!(
            schema().accept("Extra", &"x".repeat(LONGEST_SWITCHES + 1)),
            None
        );
        assert_eq!(accept("").as_deref(), Some(""));
    }
}
