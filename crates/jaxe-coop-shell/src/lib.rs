//! What of co-op stays in `jaxe.exe` for the whole run: the hooks in the title's code, the
//! overlay's present hook and the settings menu's Co-op page, and the two C exports' targets.
//! Each forwards to co-op, which is either built in (the default) or, with
//! `JAXE_COOP_LIVE=on`, loaded from its DLL (`jaxe_coop_live.dll` beside `jaxe.exe`, or
//! `JAXE_COOP_DLL`) and loaded again when it asks (`reload` on its debug port): change
//! co-op, build the DLL, reload, without restarting the title.
//!
//! **Hooks.** A hook in the title's code is never removed (`callhook` writes a jump for
//! good). Each hooked entry gets one of [`SLOTS`] forwarders here, and co-op's function is
//! only stored in the slot: hooking an entry again points the slot at the new function,
//! unhooking clears it, and a reload clears every slot before the DLL is unloaded.
//!
//! **A reload** runs on the thread of a hooked call (the game's), at the first hooked call
//! after co-op asked, outside any call into co-op: new calls into co-op are turned away,
//! the shell waits for the ones under way, then the old copy's `shutdown`, `FreeLibrary`,
//! a fresh copy of the DLL loaded (under its own name, so the file can be built again
//! while it runs), its `init` and `title_mapped`. If the DLL cannot be loaded, the shell
//! tries again every two seconds (a build under way).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use jaxe_abi::page::{OtherPage, PageAct, PageView};
use jaxe_abi::panel::Panel;
use jaxe_abi::regs::{Before, Regs};
use jaxe_coop::entry::Coop;
use jaxe_coop::host::{Host, Place};

#[cfg(windows)]
mod live;

/// Entries co-op can hook at once: [`ROWS`] rows of 16 forwarders.
pub const SLOTS: usize = ROWS * 16;
/// Rows of 16 forwarders; the `forwarders!` call below lists this many.
const ROWS: usize = 16;

/// Co-op's function for each slot (a [`Before`]; 0: none).
static TARGET: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
/// The entry each slot in use forwards from, in slot order.
static ENTRIES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Co-op's entry points now (null: none loaded).
static COOP: AtomicPtr<Coop> = AtomicPtr::new(std::ptr::null_mut());
/// Calls into co-op under way, on every thread.
static INFLIGHT: AtomicUsize = AtomicUsize::new(0);
/// New calls into co-op are turned away (a reload under way).
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Co-op asked to be loaded again.
static RELOAD: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);
/// The title as mapped, for each copy's `title_mapped`.
static TITLE: OnceLock<(usize, String)> = OnceLock::new();
/// A load that failed: how the copy before ran, and when to try again.
static PENDING: Mutex<Option<(String, Instant)>> = Mutex::new(None);
/// Whether [`PENDING`] holds one (read on every hooked call, without the lock).
static PENDING_SET: AtomicBool = AtomicBool::new(false);
/// The DLL the reload asked for ("" the usual one), who asked, and the loads of it that failed.
static REQUEST: Mutex<(String, String, u32)> = Mutex::new((String::new(), String::new(), 0));
/// A DLL asked for that fails this many loads in a row gives way to the usual one.
const TRIES: u32 = 5;

thread_local! {
    /// This thread's calls into co-op under way (a reload waits for depth 0).
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// A call into co-op under way.
struct Pass;

fn enter() -> Option<Pass> {
    INFLIGHT.fetch_add(1, Ordering::SeqCst);
    if CLOSING.load(Ordering::SeqCst) {
        INFLIGHT.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    DEPTH.with(|d| d.set(d.get() + 1));
    Some(Pass)
}

impl Drop for Pass {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get() - 1));
        INFLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

fn coop() -> Option<&'static Coop> {
    let ptr = COOP.load(Ordering::Acquire);
    // SAFETY: COOP points at a `Coop` that lives until it is swapped, which happens only
    // with no call under way (`CLOSING`, `INFLIGHT` 0).
    (!ptr.is_null()).then(|| unsafe { &*ptr })
}

/// Co-op built in or loaded (`JAXE_COOP_LIVE=on`), before the title is loaded: its
/// settings read, the overlay's and the menu's hand-off set.
pub fn start() {
    jaxe_hle::coopui::set_present_hook(present);
    jaxe_hle::settings::set_other_page(OtherPage {
        view: page_view,
        act: page_act,
    });
    let live = matches!(
        std::env::var("JAXE_COOP_LIVE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "on" | "1" | "yes"
    );
    if live && jaxe_coop::on() {
        #[cfg(windows)]
        match live::load("", "start") {
            Ok(coop) => {
                LIVE.store(true, Ordering::Relaxed);
                use_coop(coop, None);
                return;
            }
            Err(why) => {
                tracing::error!("coop: live DLL not loaded, co-op built in runs instead: {why}")
            }
        }
        #[cfg(not(windows))]
        tracing::error!("coop: no live DLL on this system, co-op built in runs instead");
    }
    use_coop(&jaxe_coop::entry::COOP, None);
}

/// The title mapped (`base`, its hash).
pub fn title_mapped(base: usize, hash: &str) {
    let _ = TITLE.set((base, hash.to_owned()));
    if let Some(_pass) = enter()
        && let Some(c) = coop()
    {
        (c.title_mapped)(base, hash);
    }
}

fn use_coop(coop: &'static Coop, resume: Option<String>) {
    COOP.store(std::ptr::from_ref(coop).cast_mut(), Ordering::Release);
    (coop.init)(host_table(), resume);
}

fn host_table() -> Host {
    Host {
        hook_entry,
        unhook,
        title_tls_index: jaxe_loader::title_tls_index,
        // Whether the program has overlay places: the fork's `coopui` says.
        has_places: jaxe_hle::coopui::HAS_PLACES,
        show,
        hide,
        move_tag: jaxe_hle::coopui::move_tag,
        slide: jaxe_hle::coopui::slide,
        log,
        log_level,
        alloc: std::alloc::alloc,
        dealloc: std::alloc::dealloc,
        realloc: std::alloc::realloc,
        reload: ask_reload,
        loaded,
        live: LIVE.load(Ordering::Relaxed),
    }
}

/// # Safety
/// `entry` is the title's mapped code, starting with `prologue`.
unsafe fn hook_entry(entry: usize, prologue: &[u8], before: Before) -> Result<(), String> {
    let mut entries = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = entries.iter().position(|&e| e == entry) {
        TARGET[slot].store(before as usize, Ordering::Release);
        return Ok(());
    }
    // No slot to spare: refused before the title's code is touched.
    let slot = entries.len();
    if slot >= SLOTS {
        return Err(format!("no hook slot left (all {SLOTS} in use)"));
    }
    TARGET[slot].store(before as usize, Ordering::Release);
    // SAFETY: the caller's promise.
    if let Err(why) =
        unsafe { jaxe_loader::callhook::hook_entry(entry, prologue, FORWARD[slot / 16][slot % 16]) }
    {
        TARGET[slot].store(0, Ordering::Release);
        return Err(format!("{why:#}"));
    }
    entries.push(entry);
    Ok(())
}

fn unhook(entry: usize) -> bool {
    let entries = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    match entries.iter().position(|&e| e == entry) {
        Some(slot) => {
            TARGET[slot].store(0, Ordering::Release);
            true
        }
        None => false,
    }
}

/// One hooked call: a reload first if asked, then co-op's function for the slot.
///
/// # Safety
/// The thunk's saved registers.
unsafe fn forward(slot: usize, regs: *mut Regs) {
    if DEPTH.with(Cell::get) == 0 {
        reload_if_asked();
    }
    let Some(_pass) = enter() else { return };
    let target = TARGET[slot].load(Ordering::Acquire);
    if target != 0 {
        // SAFETY: only `Before`s are stored, of the copy loaded now.
        let before: Before = unsafe { std::mem::transmute::<usize, Before>(target) };
        // SAFETY: the thunk's registers.
        unsafe { before(regs) };
    }
}

/// Slot `N`'s forwarder (one function per slot: the thunk passes no slot number).
unsafe extern "C" fn slot<const N: usize>(regs: *mut Regs) {
    // SAFETY: the thunk's registers.
    unsafe { forward(N, regs) }
}

macro_rules! forwarders {
    ($($row:literal)*) => {
        /// The function each slot's hook calls: row `slot / 16`, column `slot % 16`.
        static FORWARD: [[Before; 16]; ROWS] = [$(forwarders!(@row $row)),*];
    };
    (@row $row:literal) => {
        [
            slot::<{ $row * 16 }>, slot::<{ $row * 16 + 1 }>, slot::<{ $row * 16 + 2 }>, slot::<{ $row * 16 + 3 }>,
            slot::<{ $row * 16 + 4 }>, slot::<{ $row * 16 + 5 }>, slot::<{ $row * 16 + 6 }>, slot::<{ $row * 16 + 7 }>,
            slot::<{ $row * 16 + 8 }>, slot::<{ $row * 16 + 9 }>, slot::<{ $row * 16 + 10 }>, slot::<{ $row * 16 + 11 }>,
            slot::<{ $row * 16 + 12 }>, slot::<{ $row * 16 + 13 }>, slot::<{ $row * 16 + 14 }>, slot::<{ $row * 16 + 15 }>,
        ]
    };
}

// One row per number, 0 .. ROWS - 1 (the array's type checks the count).
forwarders!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);

fn ask_reload(path: &str, by: &str) -> bool {
    if !LIVE.load(Ordering::Relaxed) {
        return false;
    }
    *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = (path.to_owned(), by.to_owned(), 0);
    RELOAD.store(true, Ordering::Release);
    true
}

/// What runs now, on one line (the `build` debug command).
fn loaded() -> String {
    #[cfg(windows)]
    if LIVE.load(Ordering::Relaxed) {
        return live::describe();
    }
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    format!("built in: {exe}")
}

/// The longest a reload waits for calls into co-op under way on other threads.
const DRAIN: Duration = Duration::from_secs(2);

fn reload_if_asked() {
    // Every hooked call comes here: two atomics, no lock, unless a reload is asked or due.
    let asked = RELOAD.load(Ordering::Acquire);
    if !asked && !PENDING_SET.load(Ordering::Acquire) {
        return;
    }
    let retry = PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|(_, at)| Instant::now() >= *at);
    if !(asked || retry) || CLOSING.swap(true, Ordering::SeqCst) {
        return;
    }
    let start = Instant::now();
    while INFLIGHT.load(Ordering::SeqCst) != 0 {
        if start.elapsed() > DRAIN {
            tracing::warn!("coop: reload put off: a call into co-op is still under way");
            CLOSING.store(false, Ordering::SeqCst);
            return;
        }
        std::thread::yield_now();
    }
    RELOAD.store(false, Ordering::Release);
    reload();
    CLOSING.store(false, Ordering::SeqCst);
}

/// With no call into co-op under way and none let in.
fn reload() {
    #[cfg(windows)]
    {
        let pending = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
        PENDING_SET.store(false, Ordering::Release);
        let resume = match pending {
            Some((resume, _)) => resume,
            None => {
                let Some(old) = coop() else { return };
                let resume = (old.shutdown)();
                for target in &TARGET {
                    target.store(0, Ordering::Release);
                }
                COOP.store(std::ptr::null_mut(), Ordering::Release);
                live::unload();
                resume
            }
        };
        let started = Instant::now();
        let (path, by, failed) = REQUEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let path = if failed >= TRIES {
            tracing::warn!(asked = %path, "coop: reload: the DLL asked for failed {TRIES} times; the usual one instead");
            String::new()
        } else {
            path
        };
        match live::load(&path, &by) {
            Ok(coop) => {
                *REQUEST.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
                use_coop(coop, Some(resume));
                if let Some((base, hash)) = TITLE.get() {
                    (coop.title_mapped)(*base, hash);
                }
                tracing::info!(
                    ms = started.elapsed().as_millis() as u64,
                    "coop: reloaded: {}",
                    live::describe()
                );
            }
            Err(why) => {
                REQUEST.lock().unwrap_or_else(|e| e.into_inner()).2 += 1;
                tracing::error!("coop: reload: the DLL not loaded ({why}); trying again in 2 s");
                *PENDING.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((resume, Instant::now() + Duration::from_secs(2)));
                PENDING_SET.store(true, Ordering::Release);
            }
        }
    }
}

fn present() {
    if let Some(_pass) = enter()
        && let Some(c) = coop()
    {
        (c.present)();
    }
}

fn page_view() -> PageView {
    let Some(_pass) = enter() else {
        return PageView::default();
    };
    let Some(c) = coop() else {
        return PageView::default();
    };
    let mut view = (c.page_view)();
    // The menu keeps views; a `&'static str` of the DLL would not outlive it.
    for row in &mut view.rows {
        row.when.0 = intern(row.when.0);
    }
    view
}

fn page_act(label: &str, act: PageAct) {
    if let Some(_pass) = enter()
        && let Some(c) = coop()
    {
        (c.page_act)(label, act);
    }
}

/// `text` kept for the run, once per distinct text.
fn intern(text: &str) -> &'static str {
    static KEPT: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&k) = kept.iter().find(|&&k| k == text) {
        return k;
    }
    let k: &'static str = Box::leak(text.to_owned().into_boxed_str());
    kept.push(k);
    k
}

/// `jaxe_coop_status` (see `jaxe_coop::ctl`).
///
/// # Safety
/// `buf` is null or writable for `len` bytes.
pub unsafe fn status_into(buf: *mut u8, len: usize) -> usize {
    let Some(_pass) = enter() else { return 0 };
    // SAFETY: the caller's promise.
    coop().map_or(0, |c| unsafe { (c.status_into)(buf, len) })
}

/// `jaxe_coop_command` (see `jaxe_coop::ctl`).
///
/// # Safety
/// `line` is readable for `line_len` bytes; `out` is null or writable for `out_len` bytes.
pub unsafe fn command_into(
    line: *const u8,
    line_len: usize,
    out: *mut u8,
    out_len: usize,
) -> usize {
    let Some(_pass) = enter() else { return 0 };
    // SAFETY: the caller's promise.
    coop().map_or(0, |c| unsafe {
        (c.command_into)(line, line_len, out, out_len)
    })
}

fn show(place: Place, panel: Panel) {
    match place {
        Place::Status => jaxe_hle::coopui::show_status(panel),
        Place::Tag => jaxe_hle::coopui::show_tag(panel),
        Place::Toast => jaxe_hle::coopui::show_toast(panel),
    }
}

fn hide(place: Place) {
    match place {
        Place::Status => jaxe_hle::coopui::hide_status(),
        Place::Tag => jaxe_hle::coopui::hide_tag(),
        Place::Toast => jaxe_hle::coopui::hide_toast(),
    }
}

/// A line of the live DLL's log, into the program's.
fn log(level: u8, text: &str) {
    match level {
        0 | 1 => tracing::error!(target: "jaxe_coop", "{text}"),
        2 => tracing::warn!(target: "jaxe_coop", "{text}"),
        3 => tracing::info!(target: "jaxe_coop", "{text}"),
        4 => tracing::debug!(target: "jaxe_coop", "{text}"),
        _ => tracing::trace!(target: "jaxe_coop", "{text}"),
    }
}

fn log_level() -> u8 {
    use tracing::level_filters::LevelFilter;
    match LevelFilter::current() {
        LevelFilter::OFF => 0,
        LevelFilter::ERROR => 1,
        LevelFilter::WARN => 2,
        LevelFilter::INFO => 3,
        LevelFilter::DEBUG => 4,
        _ => 5,
    }
}

/// Whether co-op runs from its live DLL.
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// A reload now, on this thread, as a hooked call would run it (for the load and unload
/// harness, `examples/live_cycles.rs`): whether a copy is loaded after.
#[doc(hidden)]
pub fn reload_now() -> bool {
    reload_now_from("")
}

/// What runs now (the `build` debug command's line).
#[doc(hidden)]
pub fn loaded_now() -> String {
    loaded()
}

/// As [`reload_now`], from the DLL at `path` ("" the usual one).
#[doc(hidden)]
pub fn reload_now_from(path: &str) -> bool {
    if !ask_reload(path, "harness") {
        return false;
    }
    reload_if_asked();
    !COOP.load(Ordering::Acquire).is_null()
}
