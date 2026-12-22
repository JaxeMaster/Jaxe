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
