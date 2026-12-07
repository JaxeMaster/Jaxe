//! What co-op asks of the program that hosts it, and nothing else: hooking the title's
//! code, the title's TLS index, the overlay's places, the log, memory and a reload.
//!
//! The program fills a [`Host`] once ([`set`]) before anything of co-op runs. Built into
//! `jaxe.exe` it is the program's own functions; built as the live DLL (`jaxe-coop-dll`)
//! it is the same table handed over at load, so that co-op never reaches into a copy of
//! the program's statics (the overlay's, the hooks', the allocator's) of its own.
//!
//! A hook is never removed from the title's code: the program keeps a forwarder at each
//! hooked entry and points it at co-op's function, or at nothing (`unhook`, and before a
//! reload unloads the DLL).

use std::sync::OnceLock;

use jaxe_abi::panel::Panel;
use jaxe_abi::regs::Before;

/// What the program and co-op must agree on; a DLL built for another is not loaded.
/// Raise it when [`Host`] or [`crate::entry::Coop`] (or what they carry) changes.
pub const ABI: u64 = 1 << 32 | 3;

/// A place of the overlay co-op draws in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The top right corner.
    Status,
    /// Over the other player's head.
    Tag,
    /// Under the status, sliding in from the right edge.
    Toast,
}

#[derive(Clone, Copy)]
pub struct Host {
    /// Hooks the title's code at `entry` (its first instructions `prologue`, or empty: as
    /// many as can be moved, decoded there), calling `before` there; again at an entry
    /// hooked before, only points it at `before`.
    pub hook_entry: unsafe fn(entry: usize, prologue: &[u8], before: Before) -> Result<(), String>,
    /// Points the hook at `entry` at nothing (the title's code runs as if unhooked).
    pub unhook: fn(entry: usize) -> bool,
    pub title_tls_index: fn() -> Option<u32>,
    /// Whether the program has overlay places of its own (`show`, `hide`, `move_tag`,
    /// `slide` draw them). Without, those four may do nothing: `overlay = auto` then
    /// draws in co-op's own windows.
    pub has_places: bool,
    pub show: fn(Place, Panel),
    pub hide: fn(Place),
    /// Where the tag's bottom centre goes, fractions of the output from its top left.
    pub move_tag: fn(f32, f32),
    /// How far the toast stands off the right edge (0 on, 1 off).
    pub slide: fn(f32),
    /// A line of co-op's log: level (1 error .. 5 trace) and the text.
    pub log: fn(u8, &str),
    /// The most verbose level the program's log keeps now (0 off, 1 error .. 5 trace).
    pub log_level: fn() -> u8,
    /// The program's allocator, for the DLL's own (memory goes back and forth).
    pub alloc: unsafe fn(std::alloc::Layout) -> *mut u8,
    pub dealloc: unsafe fn(*mut u8, std::alloc::Layout),
    pub realloc: unsafe fn(*mut u8, std::alloc::Layout, usize) -> *mut u8,
    /// Asks for co-op to be loaded again at the title's next hooked call (co-op has tidied
    /// the world first): from the DLL at `path` (empty: the usual one), asked by `by` (a
    /// name, for `loaded`); `false` where it is built in and cannot be.
    pub reload: fn(path: &str, by: &str) -> bool,
    /// What runs now: built in, or which DLL (its path, its hash, when it was built and
    /// loaded, and by whom), on one line.
    pub loaded: fn() -> String,
    /// Whether co-op runs from the live DLL.
    pub live: bool,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// Sets the host, once; a second call is ignored.
pub fn set(host: Host) {
    let _ = HOST.set(host);
}

pub fn get() -> Option<&'static Host> {
    HOST.get()
}

/// Whether the program draws co-op's panels in overlay places of its own (no host:
/// it does not).
pub fn has_places() -> bool {
    get().is_some_and(|h| h.has_places)
}

/// Whether co-op runs from the live DLL (it can be reloaded).
pub fn live() -> bool {
    get().is_some_and(|h| h.live)
}

/// # Safety
/// `entry` is the title's mapped code, starting with `prologue`.
pub unsafe fn hook_entry(entry: usize, prologue: &[u8], before: Before) -> Result<(), String> {
    match get() {
        // SAFETY: the caller's promise.
        Some(h) => unsafe { (h.hook_entry)(entry, prologue, before) },
        None => Err("no host to hook with".into()),
    }
}

pub fn unhook(entry: usize) -> bool {
    get().is_some_and(|h| (h.unhook)(entry))
}

pub fn title_tls_index() -> Option<u32> {
    (get()?.title_tls_index)()
}

pub fn show(place: Place, panel: Panel) {
    if let Some(h) = get() {
        (h.show)(place, panel);
    }
}

pub fn hide(place: Place) {
    if let Some(h) = get() {
        (h.hide)(place);
    }
}

pub fn move_tag(x: f32, y: f32) {
    if let Some(h) = get() {
        (h.move_tag)(x, y);
    }
}

pub fn slide(off: f32) {
    if let Some(h) = get() {
        (h.slide)(off);
    }
}

/// Asks for a reload from the DLL at `path` (empty: the usual one), by `by`; `false` where
/// co-op is built in.
pub fn reload(path: &str, by: &str) -> bool {
    get().is_some_and(|h| (h.reload)(path, by))
}

/// What runs now (see [`Host::loaded`]).
pub fn loaded() -> String {
    get().map_or_else(|| "no host".to_owned(), |h| (h.loaded)())
}
