//! Co-op's entry points for the program that hosts it ([`Coop`]), the same whether co-op is
//! built into `jaxe.exe` or loaded from its live DLL (`jaxe-coop-dll`), and the hand-over
//! between one loaded copy of co-op and the next.
//!
//! **A reload**, in order:
//! 1. `reload` on the debug port: co-op turns off as the menu's Off does (the socket closed,
//!    everything it made in the world removed, on the game's thread, over a few frames),
//!    remembers how it ran ("host 7790", "join 192.168.1.20:7790") and asks the program
//!    ([`crate::host::reload`]). No tick runs after.
//! 2. The program, at the title's next hooked call and with no thread in co-op's code,
//!    calls [`Coop::shutdown`] (threads joined, ports freed), unloads the DLL, loads the
//!    new one and calls [`Coop::init`] with what the old one remembered, then
//!    [`Coop::title_mapped`] (hooks pointed at the new code).
//! 3. The new copy starts as the old one ran; its log goes on in the same file and the
//!    player is not taken back to the debug spot.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use jaxe_abi::page::{PageAct, PageView};

use crate::host::{self, Host};

/// What the program calls. Plain Rust function pointers: the program and the DLL are built
/// by the same compiler from the same sources, and [`host::ABI`] must match.
#[derive(Clone, Copy)]
pub struct Coop {
    pub abi: u64,
    /// First: the host, and how the copy before ran (`None`: the first load of this run).
    pub init: fn(Host, Option<String>),
    /// The title mapped (`base`, its hash): co-op's hooks and its start.
    pub title_mapped: fn(usize, &str),
    /// Each present: the overlay's panels kept in step.
    pub present: fn(),
    /// The settings menu's Co-op page.
    pub page_view: fn() -> PageView,
    pub page_act: fn(&str, PageAct),
    /// `jaxe_coop_status`, `jaxe_coop_command` (see [`crate::ctl`]).
    pub status_into: unsafe fn(*mut u8, usize) -> usize,
    pub command_into: unsafe fn(*const u8, usize, *mut u8, usize) -> usize,
    /// Last, before the DLL is unloaded: every thread of co-op ended; how it ran.
    pub shutdown: fn() -> String,
}

/// Co-op's entry points.
pub const COOP: Coop = Coop {
    abi: host::ABI,
    init,
    title_mapped: title_mapped_and_resume,
    present: crate::screen::feed::tick,
    page_view: crate::screen::menu::OTHER_PAGE.view,
    page_act: crate::screen::menu::OTHER_PAGE.act,
    status_into: crate::ctl::status_into,
    command_into: crate::ctl::command_into,
    shutdown,
};

static RESUMED: AtomicBool = AtomicBool::new(false);
static RELOADING: AtomicBool = AtomicBool::new(false);
/// How this copy ran, for the next ("" stopped); and how the one before ran.
static RESUME_OUT: Mutex<String> = Mutex::new(String::new());
static RESUME_IN: Mutex<Option<String>> = Mutex::new(None);

fn init(host: Host, resume: Option<String>) {
    host::set(host);
    RESUMED.store(resume.is_some(), Ordering::Relaxed);
    if resume.is_some() {
        tracing::info!(resume, "coop: loaded again (live reload)");
    }
    *RESUME_IN.lock().unwrap_or_else(|e| e.into_inner()) = resume;
    crate::start();
    crate::screen::install();
}

fn title_mapped_and_resume(base: usize, hash: &str) {
    crate::title_mapped(base, hash);
    let resume = RESUME_IN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    if !resume.is_empty() {
        match crate::control::command_literal(&resume) {
            Ok(said) => tracing::info!("coop: started again as before the reload: {said}"),
            Err(why) => {
                tracing::warn!("coop: could not start again as before the reload ({resume}): {why}")
            }
        }
    }
}

fn shutdown() -> String {
    RELOADING.store(true, Ordering::Release);
    #[cfg(windows)]
    crate::game::shutdown();
    if !crate::screen::window::stop(std::time::Duration::from_secs(2)) {
        tracing::warn!("coop: co-op's overlay windows still up at the reload");
    }
    if !crate::screen::menu::wait_threads(std::time::Duration::from_secs(5)) {
        tracing::warn!("coop: a menu command still runs at the reload");
    }
    tracing::info!("coop: shut down for a reload");
    std::mem::take(&mut *RESUME_OUT.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Whether this copy of co-op was loaded again by a live reload (not the run's first).
pub fn resumed() -> bool {
    RESUMED.load(Ordering::Relaxed)
}

/// Whether a reload is under way: no tick runs.
pub fn reloading() -> bool {
    RELOADING.load(Ordering::Acquire)
}

/// The world is tidied: no tick runs from now on, and the next copy starts with `resume`.
pub(crate) fn begin_reload(resume: String) {
    *RESUME_OUT.lock().unwrap_or_else(|e| e.into_inner()) = resume;
    RELOADING.store(true, Ordering::Release);
}
