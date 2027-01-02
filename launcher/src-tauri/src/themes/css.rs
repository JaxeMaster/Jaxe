//! What the `css` of a theme may hold. It can hide and repaint everything, which is what it is for, but it must not
//! load anything. The window's content security policy would not let it either; this says so before it is used.

use std::iter::Peekable;
use std::str::CharIndices;

use crate::text;
use crate::text::Text;

pub const LONGEST: usize = 256 << 10;

/// The rules with an `@`. None of them loads a style sheet or makes a function of its own.
const RULES: [&str; 15] = [
    "media",
    "supports",
    "container",
    "layer",
    "scope",
    "starting-style",
    "keyframes",
    "-webkit-keyframes",
    "property",
    "font-face",
    "font-feature-values",
    "font-palette-values",
    "counter-style",
    "position-try",
    "view-transition",
];
/// These take a text as an address, so what is in them is looked at more closely.
const IMAGE_SETS: [&str; 2] = ["image-set", "-webkit-image-set"];
/// What may stand in one of them. A variable could bring in an address from elsewhere.
const IN_SETS: [&str; 14] = [
    "url",
    "type",
    "calc",
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "repeating-conic-gradient",
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "color-mix",
];
/// Address functions no browser needs for a theme.
const NEVER: [&str; 4] = ["src", "image", "element", "paint"];

/// Why a theme cannot have this `css`, with the line.
pub fn problem(css: &str) -> Option<Text> {
    if css.len() > LONGEST {
        return Some(text!("themes.css.long", &(LONGEST >> 10)));
    }
    // As browsers do first.
    let css = css.replace("\r\n", "\n");
    let css = css.replace(['\r', '\x0c'], "\n").replace('\0', "\u{fffd}");
    let mut scan = Scan {
        rest: css.char_indices().peekable(),
        open: vec![],
        sets: 0,
    };
    let (at, what) = scan.run().err()?;
    let line = css[..at].matches('\n').count() + 1;
    Some(text!("themes.css.wrong", &line, what))
}

struct Scan<'a> {
    rest: Peekable<CharIndices<'a>>,
    /// The functions that are open, in lower case, and the brackets without a name as they are: `(`, `[` and `{`.
    open: Vec<String>,
    /// How many of them are image sets.
    sets: usize,
}

/// As browsers divide a style sheet into words (CSS Syntax, section 4), so that nothing written in an unusual way is
/// something else to them than here.
impl Scan<'_> {
    fn run(&mut self) -> Result<(), (usize, Text)> {
        while let Some(&(at, c)) = self.rest.peek() {
            match c {
                '/' => {
                    self.rest.next();
                    if self.rest.next_if(|(_, c)| *c == '*').is_some() {
                        self.comment();
                    }
                }
                '"' | '\'' => {
                    self.rest.next();
                    let text = self.string(c);
                    let in_type = self.open.last().is_some_and(|name| name == "type");
                    if self.sets > 0 && !in_type && !is_picture(&text) {
                        return Err((at, text!("themes.css.address", &short(&text))));
                    }
                }
                '@' => {
                    self.rest.next();
                    let name = self.word().to_ascii_lowercase();
                    if !name.is_empty() && !RULES.contains(&name.as_str()) {
                        return Err((at, text!("themes.css.rule", &format!("@{}", short(&name)))));
                    }
                }
                '(' | '[' | '{' => {
                    self.rest.next();
                    self.open.push(c.into());
                }
                ')' | ']' | '}' => {
                    self.rest.next();
                    self.close(c);
                }
                '<' => {
                    self.rest.next();
                    // `<!--` is a word of its own. Without that, its end would belong to the name after it.
                    let mark = ['!', '-', '-'];
                    let ahead = self.rest.clone().map(|(_, c)| c).take(3);
                    if ahead.eq(mark) {
                        self.rest.nth(2);
                    }
                }
                _ if is_word(c) => {
                    let name = self.word().to_ascii_lowercase();
                    if self.rest.next_if(|(_, c)| *c == '(').is_some() {
                        self.function(at, name)?;
                    }
                }
                _ => {
                    self.rest.next();
                }
            }
        }
        Ok(())
    }

    /// A bracket only ends one of its own kind that nothing else is open in. Any other means nothing.
    fn close(&mut self, bracket: char) {
        let ends = match self.open.last().map(String::as_str) {
            None => false,
            Some("[") => bracket == ']',
            Some("{") => bracket == '}',
            Some(_) => bracket == ')',
        };
        if ends && let Some(ended) = self.open.pop() {
            self.sets -= usize::from(IMAGE_SETS.contains(&ended.as_str()));
        }
    }

    /// After its opening bracket.
    fn function(&mut self, at: usize, name: String) -> Result<(), (usize, Text)> {
        let is_set = IMAGE_SETS.contains(&name.as_str());
        let known = is_set || IN_SETS.contains(&name.as_str());
        if NEVER.contains(&name.as_str()) || self.sets > 0 && !known {
            return Err((at, text!("themes.css.rule", &format!("{}()", short(&name)))));
        }
        if name != "url" {
            self.sets += usize::from(is_set);
            self.open.push(name);
            return Ok(());
        }
        while self
            .rest
            .next_if(|(_, c)| c.is_ascii_whitespace())
            .is_some()
        {}
        let text = match self.rest.next_if(|(_, c)| matches!(c, '"' | '\'')) {
            Some((_, quote)) => {
                // Something can follow the address, so it goes on like another function.
                self.open.push(name);
                self.string(quote)
            }
            None => self.address(),
        };
        if is_picture(&text) {
            Ok(())
        } else {
            Err((at, text!("themes.css.address", &short(&text))))
        }
    }

    fn comment(&mut self) {
        let mut star = false;
        for (_, c) in self.rest.by_ref() {
            if star && c == '/' {
                return;
            }
            star = c == '*';
        }
    }

    /// After the opening quote. A line end that is not escaped also ends it.
    fn string(&mut self, quote: char) -> String {
        let mut text = String::new();
        while let Some(&(_, c)) = self.rest.peek() {
            if c == '\n' {
                break;
            }
            self.rest.next();
            match c {
                _ if c == quote => break,
                // An escaped line end only continues the text on the next line.
                '\\' => text.extend(self.escaped().filter(|c| *c != '\n')),
                _ => text.push(c),
            }
        }
        text
    }

    /// The address in `url(` without quotes, up to and with the closing bracket.
    fn address(&mut self) -> String {
        let mut text = String::new();
        while let Some((_, c)) = self.rest.next() {
            match c {
                ')' => break,
                '\\' => text.extend(self.escaped()),
                _ => text.push(c),
            }
        }
        text
    }

    /// Letters, digits, `-` and `_`, whatever way they are written.
    fn word(&mut self) -> String {
        let mut word = String::new();
        while let Some((_, c)) = self.rest.next_if(|(_, c)| is_word(*c)) {
            if c != '\\' {
                word.push(c);
            } else if self.rest.peek().is_some_and(|(_, c)| *c == '\n') {
                // No escape: the backslash stands for itself and the word is over.
                break;
            } else {
                word.extend(self.escaped());
            }
        }
        word
    }

    /// After a backslash: up to six hexadecimal digits with one space after them, or the next character itself.
    fn escaped(&mut self) -> Option<char> {
        let mut code = 0;
        let mut digits = 0;
        while digits < 6
            && let Some((_, c)) = self.rest.next_if(|(_, c)| c.is_ascii_hexdigit())
        {
            code = code * 16 + c.to_digit(16).unwrap_or(0);
            digits += 1;
        }
        if digits == 0 {
            return self.rest.next().map(|(_, c)| c);
        }
        self.rest.next_if(|(_, c)| c.is_ascii_whitespace());
        let known = char::from_u32(code).filter(|c| *c != '\0');
        Some(known.unwrap_or(char::REPLACEMENT_CHARACTER))
    }
}

/// Browsers also take letters of other languages, but not all the same ones. Ending the word there finds more of what is
/// not allowed, never less.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '\\')
}

/// A picture that is in the theme itself.
fn is_picture(address: &str) -> bool {
    // Browsers leave out these and no other spaces.
    let address = address.trim_start_matches(|c| c <= ' ');
    address
        .get(..11)
        .is_some_and(|start| start.eq_ignore_ascii_case("data:image/"))
}

/// What the player is shown of a name or an address, which can be anything.
fn short(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(60).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXEL: &str = "data:image/gif;base64,R0lGODlhAQABAAAAACw=";

    #[test]
    fn ordinary_css_with_pictures_of_its_own_is_allowed() {
        for css in [
            "",
            ".nav-item { letter-spacing: 0.02em; }",
            "/* url(https://x) @import */ a::before { content: \"url(https://x) @import\"; }",
            "@media (width < 900px) { .card { background: var(--surface); } }",
            "@keyframes glow { from { opacity: 0; } } @container app (width < 1px) { a { b: calc((1px + 2px) * 3); } }",
            "@font-face { font-family: X; src: local(\"Bahnschrift\"); }",
            ".größe { font-family: メイリオ, Arial; --höhe: 1px; }",
            "a:not(.b, [c='d']) { width: min(1px, max(2px, 3px)) }",
            &format!("a {{ background: url({PIXEL}), url( '{PIXEL}' ), URL(\"{PIXEL}\"); }}"),
            &format!(
                "a {{ background: image-set(\"{PIXEL}\" 1x, url({PIXEL}) type(\"image/gif\") 2x); }}"
            ),
            "a { b: \"it\\\nstill\"; c: 'unfinished\n; d: e }",
            // Not the function, but a unit or a name that ends like it.
            "a { --b: 1url (x) -->x; } <!-- c { d: e } --> a\\",
        ] {
            assert_eq!(problem(css), None, "{css}");
        }
    }

    #[test]
    fn nothing_that_loads_is_allowed_however_it_is_written() {
        for css in [
            "@import 'x.css';",
            "@IMPORT url(x.css);",
            "@\\69mport 'x';",
            "@i\\mport 'x';",
            "@/**/import 'x'; @import 'x'",
            "@charset \"x\";",
            "@namespace x url(http://x);",
            "@function --x() { result: 1; }",
            "a { b: url(https://x/y.png) }",
            "a { b: url(  \"https://x\" ) }",
            "a { b: url(\"data:text/css,x\") }",
            "a { b: url(//x) }",
            "a { b: url(x.png) }",
            "a { b: url() }",
            "a { b: URL('/x') }",
            "a { b: \\75rl(https://x) }",
            "a { b: \\000075 rl(https://x) }",
            "a { b: u\\rl(https://x) }",
            "a { b: u\\72\r\nl(https://x) }",
            "a { b: url(d\\61 ta:text/html,x) }",
            "a { b: url(\"\\68ttps://x\") }",
            "a { b: image-set(\"https://x\" 1x) }",
            "a { b: -webkit-image-set('x.png' 1x) }",
            "a { b: image-set(var(--x) 1x) }",
            "a { b: image-set(linear-gradient(var(--x)) 1x) }",
            "a { b: image-set((\"https://x\") 1x) }",
            "a { b: src(\"https://x\") }",
            "a { b: image('x.png') }",
            "a { --b: image-set('x' 1x) }",
            // A text that ends with its line, and a comment inside a function.
            "a { b: \"\nurl(https://x) }",
            "a { b: 'x\\'\nurl(https://x) }",
            "a { b: calc(1px /* ) */ + url(x)) }",
            // A comment sign of HTML is a word of its own, not the start of the name after it.
            "a { --b: <!--url(https://x) }",
            "a { --b: <!--image-set(\"https://x\" 1x) }",
            "a { --b: -->url(https://x) }",
            // Numbers, signs and spaces before the name, and the name at the end of the file.
            "a { --b: 1.url(https://x) }",
            "a { --b: 5%url(https://x) }",
            "a { --b: +url(https://x) }",
            "a { --b: ×url(https://x) }",
            "a { --b: U+26url(https://x) url(https://x) }",
            "a { b: url(\t\n 'https://x') }",
            "a { b: url(https://x",
            "a { b: url('https://x\\",
            // A bracket of another kind does not end the function around it.
            "a { --b: image-set([)] \"https://x\" 1x) }",
            "a { --b: image-set({)} \"https://x\" 1x) }",
            "a { --b: image-set(} \"https://x\" 1x) }",
            // A space that is none to browsers makes it a file next to the launcher.
            "a { b: url(\u{a0}data:image/png,x) }",
            "@font-face { src: url(https://x/font.woff2) }",
        ] {
            assert!(problem(css).is_some(), "{css}");
        }
        for css in [
            "a { b: url(\"PIXEL\" x(')') ); c: url(https://x) }",
            // What follows an address does not end the function around it.
            "a { b: image-set(url(\"PIXEL\" y()) 'https://x' 1x) }",
            "a { b: image-set(url(\"PIXEL\" (a)) 'https://x' 1x) }",
            // A backslash at the end of a line belongs to no word.
            "a { --b: \\\nurl(https://x) }",
            // Line ends of Windows count as one, also after a backslash in a text.
            "a { b: \"\\\r\n\"; c: url(https://x); d: \"\" }",
        ] {
            assert!(problem(&css.replace("PIXEL", PIXEL)).is_some(), "{css}");
        }
    }

    #[test]
    fn the_line_and_what_is_wrong_are_named() {
        let told = problem("a {\r\n  b: c;\r\n  d: url(https://x/y) }").unwrap();
        let told = told.english();
        assert!(
            told.contains("line 3") && told.contains("https://x/y"),
            "{told}"
        );
        assert!(
            problem("\n@import 'x'")
                .unwrap()
                .english()
                .contains("@import")
        );
        assert!(problem(&" ".repeat(LONGEST + 1)).is_some());
        assert_eq!(problem(&"(".repeat(LONGEST)), None);
    }
}
