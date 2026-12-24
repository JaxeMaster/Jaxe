//! What the F10 settings menu shares between the crates that read its input, run it and draw it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
pub const RESET: u32 = 0x200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    Value,
    /// A value that can't be changed now.
    Locked,
    /// Takes effect at once.
    Now,
    /// Takes effect at the next start.
    Later,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub column: usize,
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Text(Vec<Span>),
    /// The row the cursor is on.
    Chosen(Vec<Span>),
    Rule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub columns: usize,
    pub rows: Vec<Row>,
    /// The same page for a painter that draws controls instead of text.
    pub sheet: Option<Sheet>,
}

/// The lines of settings a sheet shows at once.
pub const LINES: usize = 19;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    pub tabs: Vec<String>,
    pub tab: usize,
    /// At most `LINES`.
    pub lines: Vec<Line>,
    pub card: Card,
    /// Where the cursor is in the page, such as "3 / 28".
    pub place: String,
    /// The keys and what they do.
    pub hints: Vec<Hint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Group(String),
    Setting { label: String, chosen: bool, control: Control, when: Option<(String, Tone)> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub kind: Kind,
    pub text: String,
    /// Being changed now.
    pub editing: bool,
    pub locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The value at `at` of `of`.
    Choice { at: usize, of: usize },
    /// How far along its track, of 1000.
    Slider(u16),
    Switch(bool),
    /// Something to confirm, or keys to press.
    Button,
}

/// What the chosen setting does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub help: String,
    pub applies: Option<(String, Tone)>,
    pub note: Option<(String, Tone)>,
    pub hint: Option<Hint>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub keys: Vec<&'static str>,
    pub does: &'static str,
}

/// The press that closes the menu is still down for a while after; the mouse and the look keys wait it out.
const LET_GO: Duration = Duration::from_millis(250);

static OPEN: AtomicBool = AtomicBool::new(false);
static CLOSED: Mutex<Option<Instant>> = Mutex::new(None);
static PANEL: Mutex<Option<Arc<Panel>>> = Mutex::new(None);
static MENU: OnceLock<fn(u32)> = OnceLock::new();

/// Gives the menu that `poll` hands the held actions to.
pub fn install(menu: fn(u32)) {
    let _ = MENU.set(menu);
}

pub fn poll(held: u32) {
    if let Some(menu) = MENU.get() {
        menu(held);
    }
}

pub fn open() -> bool {
    OPEN.load(Ordering::Acquire)
}

pub fn holds_input() -> bool {
    open() || CLOSED.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at.elapsed() < LET_GO)
}

/// Shows `panel` from the next frame on; the same panel again changes nothing.
pub fn show(panel: Panel) {
    let mut shown = PANEL.lock().unwrap_or_else(|e| e.into_inner());
    if shown.as_deref() != Some(&panel) {
        *shown = Some(Arc::new(panel));
    }
    OPEN.store(true, Ordering::Release);
}

pub fn hide() {
    *CLOSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    *PANEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
    OPEN.store(false, Ordering::Release);
}

pub fn panel() -> Option<Arc<Panel>> {
    if !open() {
        return None;
    }
    PANEL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
