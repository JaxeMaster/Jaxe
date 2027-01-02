//! What longer work tells the player and asks them. In the app a job (`job.rs`) puts it in the window; `-NoGui` prints
//! it; tests answer from a script. Work takes a `&dyn Ui` and never knows which.

use std::io;
use std::path::PathBuf;

use serde::Serialize;

use crate::text;
use crate::text::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Info,
    Question,
    Warning,
    Error,
    /// To read and agree to: a title, and one text of many lines.
    Listing,
}

/// A message with buttons. The first button is the one Enter presses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Question {
    pub kind: Kind,
    /// Paragraphs.
    pub lines: Vec<Text>,
    pub buttons: Vec<Text>,
}

/// A file or folder of the player's. The path stays in Rust.
#[derive(Clone, Debug, Default)]
pub struct Pick {
    pub what: Picked,
    pub title: Option<Text>,
    /// A name and its extensions without the dot: `("Save preset", &["zip"])`.
    pub filter: Option<(&'static str, &'static [&'static str])>,
    pub start: Option<PathBuf>,
    /// The suggested name of a file to save.
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Picked {
    #[default]
    Open,
    Save,
    Folder,
}

pub trait Ui: Send + Sync {
    /// What is being done now. `part` is 0 to 1 when it is known how far that is.
    fn step(&self, text: Text, part: Option<f64>);
    /// The index of the button, `None` when the question was closed without one.
    fn ask(&self, question: Question) -> Option<usize>;
    /// A short message that needs no answer. `glyph` is a Segoe code of `src/icons/index.ts`.
    fn toast(&self, glyph: &'static str, text: Text);
    fn pick(&self, pick: Pick) -> Option<PathBuf>;
    /// The player gave up, or the launcher closes. Loops and downloads look at it and stop.
    fn cancelled(&self) -> bool;
    /// What the player gave up was a part that the rest can do without. When the launcher closes it stays given up.
    fn carry_on(&self) {}
    /// Whether there is nobody to answer: `$NoGui`.
    fn is_console(&self) -> bool {
        false
    }
}

impl dyn Ui + '_ {
    /// Yes or No. Closing it is a No.
    pub fn confirm(&self, lines: Vec<Text>) -> bool {
        let buttons = vec![text!("ui.btn.Yes"), text!("ui.btn.No")];
        let kind = Kind::Question;
        self.ask(Question {
            kind,
            lines,
            buttons,
        }) == Some(0)
    }

    /// A message to read before the work goes on.
    pub fn say(&self, kind: Kind, lines: Vec<Text>) {
        let buttons = vec![text!("app.ok")];
        self.ask(Question {
            kind,
            lines,
            buttons,
        });
    }

    /// `Err(Stop::Cancelled)` once the player gave up.
    pub fn check(&self) -> Done {
        if self.cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Why work ended early.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    /// By the player's own choice, which needs no message.
    Cancelled,
    /// What to tell the player, in paragraphs.
    Failed(Vec<Text>),
}

pub type Done<T = ()> = Result<T, Stop>;

impl From<Text> for Stop {
    fn from(text: Text) -> Self {
        Self::Failed(vec![text])
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        // Preserve ERROR_VIRUS_INFECTED and ERROR_VIRUS_DELETED across a download worker.
        if cfg!(windows) && matches!(error.raw_os_error(), Some(225 | 226)) {
            return text!("app.fileBlocked", &error).into();
        }
        Self::Failed(vec![text!("app.fileError", &error)])
    }
}

/// For `-NoGui`: prints to the console, takes the first button of a message and No for a question, picks nothing.
pub struct Console;

impl Ui for Console {
    fn step(&self, _: Text, _: Option<f64>) {}

    fn ask(&self, question: Question) -> Option<usize> {
        for line in &question.lines {
            eprintln!("{}", line.english());
        }
        (!matches!(question.kind, Kind::Question | Kind::Listing)).then_some(0)
    }

    fn toast(&self, _: &'static str, text: Text) {
        eprintln!("{}", text.english());
    }

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        None
    }

    fn cancelled(&self) -> bool {
        false
    }

    fn is_console(&self) -> bool {
        true
    }
}

/// Answers from a list and remembers what it was told, for tests.
#[derive(Default)]
pub struct Script {
    /// Buttons to press, the next one last. Without one a question fails the test.
    pub answers: std::sync::Mutex<Vec<Option<usize>>>,
    /// Files to pick, the next one last.
    pub files: std::sync::Mutex<Vec<PathBuf>>,
    /// The English of every question and toast.
    pub told: std::sync::Mutex<Vec<String>>,
    pub stop: std::sync::atomic::AtomicBool,
}

impl Script {
    pub fn answering(answers: &[Option<usize>]) -> Self {
        let answers = answers.iter().rev().copied().collect();
        Self {
            answers: std::sync::Mutex::new(answers),
            ..Self::default()
        }
    }

    pub fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }
}

impl Ui for Script {
    fn step(&self, _: Text, _: Option<f64>) {}

    fn ask(&self, question: Question) -> Option<usize> {
        let lines: Vec<_> = question.lines.iter().map(Text::english).collect();
        let lines = lines.join("\n");
        self.told.lock().unwrap().push(lines.clone());
        let next = self.answers.lock().unwrap().pop();
        next.unwrap_or_else(|| {
            assert!(question.buttons.len() == 1, "nobody expected: {lines}");
            Some(0)
        })
    }

    fn toast(&self, _: &'static str, text: Text) {
        self.told.lock().unwrap().push(text.english());
    }

    fn pick(&self, _: Pick) -> Option<PathBuf> {
        self.files.lock().unwrap().pop()
    }

    fn cancelled(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn carry_on(&self) {
        self.stop.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}
