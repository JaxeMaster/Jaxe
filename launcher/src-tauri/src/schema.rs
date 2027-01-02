//! What the launcher knows about its settings: `schema/settings.json`, made from `release/jaxe.ps1` by `pnpm
//! sync`. The window reads the same file.

use std::sync::{LazyLock, OnceLock};

use serde::Deserialize;

#[derive(Deserialize)]
pub struct Schema {
    /// Every key of `jaxe.ini` with its default, in the order `Save-Settings` writes them.
    pub defaults: Vec<(String, String)>,
    /// The choices of the Resolution row that are saved under `Ultrawide`.
    pub ultrawide: Vec<String>,
    /// `$FixList`.
    pub fixes: Vec<Fix>,
    /// `$FixListKeys`: switches with a comma list, of which a fix only sets its own entry.
    #[serde(rename = "switchLists")]
    pub switch_lists: Vec<String>,
    pub themes: Vec<Theme>,
    pub languages: Vec<Language>,
    pages: Vec<Page>,
    /// The community server's address.
    pub community: String,
    /// The engine's switches the guide lists.
    pub switches: Vec<Switch>,
}

#[derive(Deserialize)]
pub struct Switch {
    pub name: String,
    pub example: String,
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
    pub surface: String,
    pub text: String,
}

/// A fix sets switches or settings.
#[derive(Deserialize)]
pub struct Fix {
    pub key: String,
    /// Name and value.
    pub switches: Vec<(String, String)>,
    /// Key, the value with the fix and the one without.
    pub settings: Vec<(String, String, String)>,
}

#[derive(Deserialize)]
pub struct Language {
    pub name: String,
    /// With its English name, as the row shows it.
    pub label: String,
    pub code: String,
}

#[derive(Deserialize)]
struct Page {
    key: String,
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    title: String,
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    key: String,
    kind: String,
    /// The choice "Back to default" takes.
    base: String,
    choices: Vec<String>,
}

/// A row and where the window has it.
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub page: &'a str,
    pub section: &'a str,
    pub key: &'a str,
    /// `toggle`, `seg`, `combo`, `slider`, `swatch` or `text`.
    pub kind: &'a str,
    pub base: &'a str,
    pub choices: &'a [String],
}

/// Settings the window shows and changes elsewhere than in a row.
const OTHERS: [&str; 2] = ["Ultrawide", "CheckUpdatesOnPlay"];

/// Longest text accepted for Advanced switches. Windows allows 32,767 characters for a whole environment.
const LONGEST_SWITCHES: usize = 16_000;

pub fn schema() -> &'static Schema {
    static SCHEMA: OnceLock<Schema> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("../../schema/settings.json"))
            .expect("schema/settings.json is made by pnpm sync")
    })
}

impl Schema {
    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.pages
            .iter()
            .flat_map(|page| &page.sections)
            .flat_map(|section| &section.rows)
    }

    /// Every row, in the order of the window.
    pub fn places(&self) -> impl Iterator<Item = Place<'_>> {
        self.pages.iter().flat_map(|page| {
            page.sections.iter().flat_map(|section| {
                section.rows.iter().map(|row| Place {
                    page: &page.key,
                    section: &section.title,
                    key: &row.key,
                    kind: &row.kind,
                    base: &row.base,
                    choices: &row.choices,
                })
            })
        })
    }

    /// The keys the window gets to see: those with a row, and the few others it shows. A list of what is allowed,
    /// so the tester key, paths and whatever a later version adds never reach the web view by themselves.
    pub fn visible(&self) -> impl Iterator<Item = &str> {
        self.rows().map(|row| row.key.as_str()).chain(OTHERS)
    }

    /// What a row offers; empty for a key without a row.
    pub fn choices(&self, key: &str) -> &[String] {
        let row = self.rows().find(|row| row.key == key);
        row.map_or(&[], |row| &row.choices)
    }

    /// The value to save when the window may set `key` to `value`: a key with a row and one of its choices.
    pub fn accept(&self, key: &str, value: &str) -> Option<String> {
        let row = self.rows().find(|row| row.key == key);
        if row.is_none() && !OTHERS.contains(&key) {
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

/// `schema/places.json`: the switches of the engine whose value is a file, a folder or an address.
#[derive(Deserialize)]
struct Places {
    /// How their names end.
    endings: Vec<String>,
    /// Those with another name.
    names: Vec<String>,
}

fn is_place(entry: &str) -> bool {
    static PLACES: LazyLock<Places> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../schema/places.json")).expect("a valid list")
    });
    let (name, value) = entry.split_once('=').unwrap_or(("", entry));
    // As `read_switches` in launch/plan.rs has it: a start knows more letters than those of a plain comparison.
    let name = name.trim().to_uppercase();
    let value = value.trim();
    PLACES.endings.iter().any(|end| name.ends_with(end))
        || PLACES.names.contains(&name)
        || value.contains(['\\', '/', ':'])
        || value.to_lowercase().ends_with(".dll")
        || !value.is_empty() && value.chars().all(|c| c == '.')
}

/// The entries of Advanced switches that are not in `before` and name a file, a folder or an address. The engine loads
/// and writes what they name, so the window alone cannot set them. `newPlaces` in src/state/values.ts is the same.
pub fn new_places<'a>(before: &str, now: &'a str) -> Vec<&'a str> {
    let known: Vec<&str> = before.split(';').map(str::trim).collect();
    now.split(';')
        .map(str::trim)
        .filter(|entry| is_place(entry) && !known.contains(entry))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_switches_that_name_a_place_are_found() {
        const BEFORE: &str = r"JAXE_VSYNC=1; JAXE_DATA_DIR=D:\jaxe";
        for plain in [
            "",
            "JAXE_FRAME_RATE=60;JAXE_VSYNC=0",
            r"JAXE_DATA_DIR=D:\jaxe;JAXE_A=x.y",
            "JAXE_RECORD_FIRST=4;JAXE_MINIDUMPS=0;JAXE_CAPTURE_FRAMES=1,2",
            "JAXE_FRAME_RATE=60.;JAXE_A=ı",
        ] {
            assert!(new_places(BEFORE, plain).is_empty(), "{plain}");
        }
        for place in [
            r"JAXE_ULTRAWIDE_DLL=\\host\share\x.dll",
            "jaxe_coop_dll = near.dll",
            "JAXE_X=near.DLL",
            "JAXE_LOG=c:log.txt",
            "JAXE_CACHE_DIR=near",
            r"JAXE_DATA_DIR=D:\other",
            // `read_switches` makes the names upper case.
            "JAXE_COOP_DıR=mods",
            "JAXE_SCREENſHOTS=mods",
            "JAXE_ULTRAWIDE_OPTıONS=mods",
            "JAXE_X_ﬁLE=mods",
            "JAXE_A=..",
            "JAXE_A= . ",
            "jaxe_shader_replace=near",
            "JAXE_SHADER_SAVE=near",
            "JAXE_SCREENSHOTS=near",
            "JAXE_CAPTURE=near",
            "JAXE_EMIT_DUMP=near",
            "JAXE_UPLOAD_JOURNAL=near.bin",
            "JAXE_COOP_PEER=203.0.113.9",
            "jaxe_coop_peer=example",
            "JAXE_COOP_BIND=0.0.0.0",
        ] {
            let now = format!(r"JAXE_VSYNC=1; {place} ;JAXE_DATA_DIR=D:\jaxe");
            assert_eq!(new_places(BEFORE, &now), [place.trim()], "{place}");
        }
    }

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
    fn only_choices_of_a_row_are_accepted() {
        let accept = |k, v| schema().accept(k, v);
        assert_eq!(accept("Upscaler", "XeSS").as_deref(), Some("XeSS"));
        assert_eq!(accept("Upscaler", "xess"), None);
        assert_eq!(accept("Upscaler", "DLSS"), None);
        assert_eq!(accept("Language", "日本語").as_deref(), Some("日本語"));
        assert_eq!(accept("Language", "日本語 (Japanese)"), None);
        assert_eq!(accept("CheckUpdatesOnPlay", "On").as_deref(), Some("On"));
        assert_eq!(accept("DrawDistance", "75%").as_deref(), Some("75%"));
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
