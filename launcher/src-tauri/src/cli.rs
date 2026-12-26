//! The command line, with the parameters of `jaxe.ps1` and PowerShell's way of writing them: `-Tune 60`, `-tune:60`,
//! `-T 60`, `-NoGui:$false`, and `60` alone for the first of the parameters with a place.

use crate::mcp::Level;
use crate::text;
use crate::text::Text;

/// What the command line changes about every start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `-IrradianceLimit`.
    pub irradiance_limit: bool,
    /// `-Rx6700Test`.
    pub rx6700_test: bool,
    /// `-MeshGuardTest`.
    pub mesh_guard_test: bool,
    /// `-MeshLaneTest`.
    pub mesh_lane_test: bool,
    /// `-DefaultTheme`: starts without the player's own theme, for one that makes the window unusable. Not in `jaxe.ps1`,
    /// which has no such themes.
    pub default_theme: bool,
    /// There is no window: `-NoGui`, and `-Tune`, which never had one.
    pub no_gui: bool,
}

/// `param()` of `jaxe.ps1`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub options: Options,
    /// `-Tune`: a frame rate. 0 without one.
    pub tune: i32,
    pub benchmark: bool,
    /// `-SaveIdentity`: "" without one.
    pub save_identity: String,
    pub portable_save: Option<PortableSave>,
    pub preview_launch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortableSave {
    Export,
    Restore,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Switch,
    Number,
    Text,
}

/// The names, in the order of `param()`, and then the one `jaxe.ps1` does not have. The ones that are no switch also have
/// a place in it.
const PARAMETERS: [(&str, Kind); 11] = [
    ("NoGui", Kind::Switch),
    ("Tune", Kind::Number),
    ("Benchmark", Kind::Switch),
    ("IrradianceLimit", Kind::Switch),
    ("MeshGuardTest", Kind::Switch),
    ("MeshLaneTest", Kind::Switch),
    ("Rx6700Test", Kind::Switch),
    ("SaveIdentity", Kind::Text),
    ("PortableSave", Kind::Text),
    ("PreviewLaunch", Kind::Switch),
    ("DefaultTheme", Kind::Switch),
];

/// `-Mcp <level>`, a parameter that only this launcher has: it serves coding assistants (`mcp/serve.rs`). It has no place
/// and no short form, and goes with no other parameter. An assistant's program reads what the launcher prints and nobody
/// sees a message box, so it is looked for first and what is wrong with it is told in one line. `None` without it.
pub fn mcp(words: &[String]) -> Option<Result<Level, &'static str>> {
    const USE: &str = "-Mcp needs a level and nothing else: -Mcp Read, -Mcp Settings or -Mcp Play.";
    let is_it =
        |word: &String| named(word).is_some_and(|(name, _)| name.eq_ignore_ascii_case("Mcp"));
    let at = words.iter().position(is_it)?;
    let (_, value) = named(&words[at])?;
    let level = match (value, words) {
        (Some(level), [_]) => level,
        (None | Some(""), [_, level]) if at == 0 => level,
        _ => return Some(Err(USE)),
    };
    Some(Level::parse(level).ok_or(USE))
}

/// What is wrong with a value is told without the value: it can be anything, and the message can end up in a report.
impl Line {
    pub fn parse(words: impl IntoIterator<Item = String>) -> Result<Self, Text> {
        let mut line = Self::default();
        let mut set: Vec<&str> = vec![];
        let mut places = vec![];
        let mut words = words.into_iter().peekable();
        while let Some(word) = words.next() {
            let Some((name, value)) = named(&word) else {
                places.push(word);
                continue;
            };
            let (name, kind) = find(name)?;
            if set.contains(&name) {
                return Err(text!("start.cli.twice", &name));
            }
            set.push(name);
            let value = match value {
                Some("") => words.next(),
                Some(value) => Some(value.to_owned()),
                None if kind == Kind::Switch => Some("true".to_owned()),
                None => words.next_if(|next| named(next).is_none()),
            };
            line.set(name, kind, value.as_deref())?;
        }
        let mut free = PARAMETERS
            .iter()
            .filter(|(name, kind)| *kind != Kind::Switch && !set.contains(name));
        for value in &places {
            let (name, kind) = free.next().ok_or_else(|| text!("start.cli.place"))?;
            line.set(name, *kind, Some(value))?;
        }
        line.options.no_gui |= line.tune != 0;
        Ok(line)
    }

    /// Without a window: the start, Tune or the preview, and then the end.
    pub fn is_windowless(&self) -> bool {
        self.options.no_gui
    }

    fn set(&mut self, name: &str, kind: Kind, value: Option<&str>) -> Result<(), Text> {
        let Some(value) = value else {
            let kind = match kind {
                Kind::Number => "System.Int32",
                _ => "System.String",
            };
            return Err(text!("start.cli.missing", &name, &kind));
        };
        match name {
            "Tune" => {
                self.tune = number(value).ok_or_else(|| text!("start.cli.number", &name))?;
            }
            "SaveIdentity" => value.clone_into(&mut self.save_identity),
            "PortableSave" => {
                self.portable_save = Some(match value {
                    _ if value.eq_ignore_ascii_case("Export") => PortableSave::Export,
                    _ if value.eq_ignore_ascii_case("Restore") => PortableSave::Restore,
                    _ => return Err(text!("start.cli.set", &name, &"Export,Restore")),
                });
            }
            _ => {
                let on = truth(value).ok_or_else(|| text!("start.cli.switch", &name))?;
                *self.switch(name) = on;
            }
        }
        Ok(())
    }

    fn switch(&mut self, name: &str) -> &mut bool {
        match name {
            "NoGui" => &mut self.options.no_gui,
            "Benchmark" => &mut self.benchmark,
            "IrradianceLimit" => &mut self.options.irradiance_limit,
            "MeshGuardTest" => &mut self.options.mesh_guard_test,
            "MeshLaneTest" => &mut self.options.mesh_lane_test,
            "Rx6700Test" => &mut self.options.rx6700_test,
            "DefaultTheme" => &mut self.options.default_theme,
            _ => &mut self.preview_launch,
        }
    }
}

/// A word that names a parameter: its name, and what follows a colon. A dash can be any of those a text program makes.
fn named(word: &str) -> Option<(&str, Option<&str>)> {
    let dash = |c: char| "-–—―".contains(c);
    let rest = word.strip_prefix(dash)?;
    let rest = rest.strip_prefix(dash).unwrap_or(rest);
    if !rest.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }
    Some(match rest.split_once(':') {
        Some((name, value)) => (name, Some(value)),
        None => (rest, None),
    })
}

/// A parameter by its name, or by a beginning that only one has.
fn find(name: &str) -> Result<(&'static str, Kind), Text> {
    let starts = |full: &str| {
        full.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
    };
    let found: Vec<_> = PARAMETERS.iter().filter(|(full, _)| starts(full)).collect();
    let plain = name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric());
    let shown = if plain { name } else { "?" };
    match found[..] {
        [one] => Ok(*one),
        [] => Err(text!("start.cli.unknown", &shown)),
        _ => {
            let names: Vec<_> = found.iter().map(|(name, _)| format!("-{name}")).collect();
            Err(text!("start.cli.ambiguous", &shown, &names.join(" ")))
        }
    }
}

fn truth(value: &str) -> Option<bool> {
    match value.trim_start_matches('$').to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// `[int]'...'`: also a fraction, which is rounded, and `0x`.
fn number(value: &str) -> Option<i32> {
    let value = value.trim();
    if value.is_empty() {
        return Some(0);
    }
    if let Some(hex) = value.strip_prefix("0x").or(value.strip_prefix("0X")) {
        return u32::from_str_radix(hex, 16).ok().map(|n| n as i32);
    }
    let digits = |c: char| c.is_ascii_digit() || "+-.eE".contains(c);
    let number: f64 = value.parse().ok().filter(|_| value.chars().all(digits))?;
    let number = number.round_ties_even();
    let range = f64::from(i32::MIN)..=f64::from(i32::MAX);
    range.contains(&number).then_some(number as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Line, String> {
        let words = line.split(' ').filter(|w| !w.is_empty()).map(str::to_owned);
        Line::parse(words).map_err(|text| text.english())
    }

    #[test]
    fn parameters_are_written_as_in_powershell() {
        let plain = parse("").unwrap();
        assert_eq!(plain, Line::default());
        assert!(!plain.is_windowless());
        for line in [
            "-NoGui",
            "-nogui",
            "-No",
            "-N",
            "--NoGui",
            "\u{2013}NoGui",
            "-NoGui:$true",
            "-NoGui: true",
        ] {
            assert!(parse(line).unwrap().options.no_gui, "{line}");
        }
        for line in ["-NoGui:$false", "-NoGui:false"] {
            assert!(!parse(line).unwrap().options.no_gui, "{line}");
        }
        for line in [
            "-Tune 60",
            "-T 60",
            "-tune:60",
            "-Tune: 60",
            "60",
            "-Tune 0x3C",
            "-Tune 59.6",
        ] {
            let line = parse(line).unwrap();
            assert!(line.tune == 60 && line.is_windowless(), "{line:?}");
        }
        assert_eq!(parse("-Tune -5").unwrap().tune, -5);
        let all = parse(
            "-Benchmark -IrradianceLimit -MeshG -MeshL -Rx -SaveIdentity abc -PortableSave restore -Pr -NoGui",
        )
        .unwrap();
        let options = Options {
            irradiance_limit: true,
            rx6700_test: true,
            mesh_guard_test: true,
            mesh_lane_test: true,
            default_theme: false,
            no_gui: true,
        };
        assert_eq!(all.options, options);
        assert!(all.benchmark && all.preview_launch && all.save_identity == "abc");
        assert_eq!(all.portable_save, Some(PortableSave::Restore));
        for line in [
            "-DefaultTheme",
            "-defaulttheme",
            "-D",
            "-DefaultTheme -NoGui",
        ] {
            assert!(parse(line).unwrap().options.default_theme, "{line}");
        }
        // By their place: the first that has no value yet.
        let places = parse("abc -NoGui -Tune 0 Export").unwrap();
        assert_eq!(places.save_identity, "abc");
        assert_eq!(places.portable_save, Some(PortableSave::Export));
    }

    #[test]
    fn a_server_for_assistants_needs_a_level_and_nothing_else() {
        let mcp = |line: &str| {
            let words: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
            super::mcp(&words)
        };
        for (line, level) in [
            ("-Mcp Read", Level::Read),
            ("-mcp settings", Level::Settings),
            ("--mcp:PLAY", Level::Play),
            ("-Mcp: Play", Level::Play),
        ] {
            assert_eq!(mcp(line), Some(Ok(level)), "{line}");
        }
        for line in [
            "-Mcp",
            "-Mcp:",
            "-Mcp All",
            "-Mcp:Read Play",
            "-Mcp Read -NoGui",
            "-NoGui -Mcp Read",
            "Read -Mcp",
            "-Mcp -Mcp",
        ] {
            assert!(matches!(mcp(line), Some(Err(_))), "{line}");
        }
        for line in ["", "-NoGui", "Mcp", "-McpX Read", "-SaveIdentity Mcp"] {
            assert_eq!(mcp(line), None, "{line}");
        }
        // Not a parameter among the others, whose short forms and places stay as they are.
        assert!(parse("-Mc Read").is_err());
        assert_eq!(parse("Read").unwrap_err(), parse("x").unwrap_err());
    }

    #[test]
    fn a_wrong_line_is_an_error_that_does_not_repeat_values() {
        let cases = [
            (
                "-Foo",
                "A parameter cannot be found that matches parameter name 'Foo'.",
            ),
            (
                "-Foo:secret",
                "A parameter cannot be found that matches parameter name 'Foo'.",
            ),
            (
                "-a.secret",
                "A parameter cannot be found that matches parameter name '?'.",
            ),
            (
                "-Mesh",
                "Parameter cannot be processed because the parameter name 'Mesh' is ambiguous. Possible matches \
                 include: -MeshGuardTest -MeshLaneTest.",
            ),
            (
                "-Tune",
                "Missing an argument for parameter 'Tune'. Specify a parameter of type 'System.Int32' and try again.",
            ),
            (
                "-SaveIdentity -NoGui",
                "Missing an argument for parameter 'SaveIdentity'. Specify a parameter of type 'System.String' and \
                 try again.",
            ),
        ];
        for (line, error) in cases {
            assert_eq!(parse(line).unwrap_err(), error, "{line}");
        }
        for line in [
            "-Tune secret",
            "-Tune inf",
            "-Tune 9999999999",
            "-NoGui:secret",
            "-NoGui:1",
            "-PortableSave secret",
            "-NoGui -NoGui",
            "60 a Export secret",
        ] {
            let error = parse(line).unwrap_err();
            assert!(
                !error.contains("secret") && error.ends_with('.') | error.contains(" set "),
                "{error}"
            );
        }
    }
}
