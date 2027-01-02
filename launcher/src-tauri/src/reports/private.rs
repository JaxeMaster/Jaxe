//! What a report must not show: keys and other secrets, the names of this PC and its player, network addresses.
//!
//! Nothing may stay here that `jaxe.ps1` removes; more may go. .NET's `\b`, `\w`, `\d` and other cases of a letter are not
//! those of Rust, so a word ends here at everything but an ASCII letter, digit or `_`. And everything is looked for in the
//! text as it was: a part that is gone already could have been the beginning of the next one.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use super::pattern;

const REDACTED: &str = "<redacted>";
const ADDRESS: &str = "<ip>";

/// A part of a text that must go, and what is there instead.
type Part = (Range<usize>, &'static str);

/// A pattern for these words in any case. Rust knows all the other cases that .NET takes for a letter but those of an i,
/// which are more with Turkish settings.
fn any_case(words: &str) -> Regex {
    let words = words.replace(['i', 'I', '\u{130}', '\u{131}'], "[iI\u{130}\u{131}]");
    Regex::new(&format!("(?i){words}")).expect("a valid pattern")
}

/// The text without these parts. Those that touch each other's inside are one.
fn without(text: &str, mut parts: Vec<Part>) -> String {
    parts.sort_by_key(|(part, _)| part.start);
    let mut rest = String::with_capacity(text.len());
    let mut copied = 0;
    for (part, stand_in) in parts {
        if part.start >= copied {
            rest.push_str(&text[copied..part.start]);
            rest.push_str(stand_in);
        }
        copied = copied.max(part.end);
    }
    rest.push_str(&text[copied..]);
    rest
}

/// `Protect-ReportSecrets`. Goes before any cut of a text, which could leave half a secret.
pub fn secrets(text: &str) -> String {
    without(text, secret_parts(text))
}

fn secret_parts(text: &str) -> Vec<Part> {
    // Also within a word: in an address the key can follow an escaped character, `%3Djxt_...`.
    static KEY: LazyLock<Regex> = pattern!("(?i)jxt_[a-z0-9_\u{130}\u{131}-]{16,}");
    // Free-form Advanced switches can carry anything. Only simple diagnostic values stay, and never one under a name
    // that sounds like a secret.
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        any_case(concat!(
            r"(?-u:\b{start-half})(?:(?:JAXE_\w*(?:TOKEN|SECRET|PASS|PWD|CREDENTIAL|AUTH|COOKIE|KEY|WEBHOOK|URL|URI|SESSION",
            r"|COOP_(?:PEER|BIND|NAME))\w*|shaderDirectory|TesterKey|TesterName|X-Jaxe-Tester|Authorization",
            r"|(?:api|access|private)[_-]?key|(?:access[_-]?|refresh[_-]?)?token|password|client[_-]?secret)",
            r#"["']?[ \t]*[=:]|(?<own>JAXE_\w+["']?[ \t]*=))"#,
        ))
    });
    static SIMPLE: LazyLock<Regex> = pattern!(concat!(
        r"(?i-u)^[ \t]*(?:[-+]?[0-9]{1,10}(?:\.[0-9]{1,8})?|on|off|auto|true|false|yes|no|default|exact|native|low|medium",
        r"|high|ultra|fsr|xess|dlss|info|debug|warn|error|trace)[ \t]*(?:;|$)",
    ));
    let keys = KEY.find_iter(text).map(|key| (key.range(), REDACTED));
    let mut parts: Vec<_> = keys.collect();
    let mut at = 0;
    while let Some(field) = FIELD.captures_at(text, at) {
        let name = field.get(0).map_or(at..text.len(), |m| m.range());
        let end = text[name.end..].find(['\r', '\n']);
        let value = name.end..end.map_or(text.len(), |n| name.end + n);
        if field.name("own").is_some() && SIMPLE.is_match(&text[value.clone()]) {
            // After its J: another name can begin within this one.
            at = name.start + 1;
        } else {
            at = value.end;
            parts.push((value, REDACTED));
        }
    }
    parts
}

/// The network addresses in a text with these secrets. They end where a secret begins or ends, or go on through it, as
/// if it was there or not.
fn address_parts(text: &str, secrets: &[Part]) -> Vec<Part> {
    // More than four numbers go whole: which four `jaxe.ps1` takes depends on the letters around them.
    static IPV4: LazyLock<Regex> =
        pattern!(r"(?-u:\b{start-half})(?:\d{1,3}\.){3,}\d{1,3}(?-u:\b{end-half})");
    let find = |text: &str| {
        let ipv4 = IPV4.find_iter(text).map(|found| found.range());
        let all = ipv4.chain(ipv6(text)).map(|part| (part, ADDRESS));
        all.collect::<Vec<_>>()
    };
    if secrets.is_empty() {
        return find(text);
    }
    // The same text with a sign that is in no address for the first letter of each secret, or for all of it.
    let marked = |all: bool| {
        let mut bytes = text.as_bytes().to_vec();
        for (part, _) in secrets {
            let first = text[part.clone()].chars().next().map_or(0, char::len_utf8);
            let end = if all { part.end } else { part.start + first };
            bytes[part.start..end].fill(b'<');
        }
        String::from_utf8_lossy(&bytes).into_owned()
    };
    [marked(false), marked(true)]
        .iter()
        .flat_map(|text| find(text))
        .collect()
}

/// IPv6 addresses in any form: a whole run of hexadecimal digits and colons that has `::` or eight groups. A time like
/// 12:34:56 has neither.
fn ipv6(text: &str) -> impl Iterator<Item = Range<usize>> {
    static RUN: LazyLock<Regex> = pattern!("[0-9a-fA-F:]{6,}");
    static EIGHT: LazyLock<Regex> = pattern!("^(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]");
    let part_of_word =
        |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'));
    RUN.find_iter(text)
        .filter(move |found| {
            let run = found.as_str();
            run.len() <= 39
                && (run.contains("::") || EIGHT.is_match(run))
                && !part_of_word(text[..found.start()].chars().next_back())
                && !part_of_word(text[found.end()..].chars().next())
        })
        .map(|found| found.range())
}

/// Who uses this PC and what it is called.
#[derive(Clone, Debug, Default)]
pub struct Names {
    /// `%USERNAME%`.
    pub user: String,
    /// `%COMPUTERNAME%`.
    pub pc: String,
    /// The name of the player's folder, which can differ from the user name.
    pub folder: String,
    /// `%USERDOMAIN%`.
    pub domain: String,
}

impl Names {
    pub fn here() -> Self {
        let get = |name| std::env::var(name).unwrap_or_default();
        let folder = std::env::home_dir()
            .and_then(|home| Some(home.file_name()?.to_string_lossy().into_owned()));
        Self {
            user: get("USERNAME"),
            pc: get("COMPUTERNAME"),
            folder: folder.unwrap_or_default(),
            domain: get("USERDOMAIN"),
        }
    }
}

/// Takes the names of this PC out of texts.
pub struct Shield {
    names: Vec<(Regex, &'static str)>,
    /// For logs that stay on this PC, where only the user name goes. Any length.
    user: Option<Regex>,
}

impl Shield {
    pub fn new(names: &Names) -> Self {
        let same = names.domain.to_lowercase() == names.pc.to_lowercase();
        let domain = if same { "" } else { &names.domain };
        let all = [
            (&*names.user, 2, "user"),
            (&*names.pc, 3, "pc"),
            (&*names.folder, 2, "user"),
            (domain, 3, "domain"),
        ];
        let pattern = |name: &str| any_case(&regex::escape(name));
        Self {
            names: all
                .into_iter()
                .filter(|(name, shortest, _)| name.encode_utf16().count() >= *shortest)
                .map(|(name, _, stand_in)| (pattern(name), stand_in))
                .collect(),
            user: (!names.user.is_empty()).then(|| pattern(&names.user)),
        }
    }

    pub fn here() -> Self {
        Self::new(&Names::here())
    }

    /// Hides these values too, wherever they are. One or two letters are no secret and in every word.
    pub fn hiding(mut self, values: &[String]) -> Self {
        let values = values.iter().map(|value| value.trim());
        let long = values.filter(|value| value.chars().count() > 2);
        self.names
            .extend(long.map(|value| (any_case(&regex::escape(value)), REDACTED)));
        self
    }

    /// `Protect-ReportText`: for text that leaves the PC.
    pub fn text(&self, text: &str) -> String {
        let mut parts = secret_parts(text);
        let addresses = address_parts(text, &parts);
        for (name, stand_in) in &self.names {
            parts.extend(name_parts(name, stand_in, text));
        }
        parts.extend(addresses);
        without(text, parts)
    }

    /// The secrets and the user name taken out, for a log that stays on this PC.
    pub fn local(&self, text: &str) -> String {
        let mut parts = secret_parts(text);
        if let Some(user) = &self.user {
            parts.extend(name_parts(user, "user", text));
        }
        without(text, parts)
    }

    /// The place of the user name that begins before `end`, at or after `from`.
    pub fn user_at(&self, text: &str, from: usize, end: usize) -> Option<(usize, usize)> {
        let found = self.user.as_ref()?.find_at(text, from)?;
        (found.start() < end).then(|| (found.start(), found.end()))
    }
}

/// Every place of a name, also where two of them overlap.
fn name_parts(name: &Regex, stand_in: &'static str, text: &str) -> Vec<Part> {
    let mut parts = vec![];
    let mut at = 0;
    while let Some(found) = name.find_at(text, at) {
        let first = found.as_str().chars().next().map_or(1, char::len_utf8);
        at = found.start() + first;
        parts.push((found.range(), stand_in));
    }
    parts
}
