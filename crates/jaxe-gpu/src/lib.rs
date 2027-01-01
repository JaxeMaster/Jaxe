//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

// Identify a thread by its actual role on first use, independent of the
// order in which the game creates threads or reuses Windows thread IDs.
static ON_TITLE_PRESENT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Register before the title starts. Called once per presenting thread.
pub fn on_title_present(start: fn()) {
    let _ = ON_TITLE_PRESENT.set(start);
}

macro_rules! title_role {
    ($name:literal) => {{
        jaxe_tracy::title_thread_name($name);
        #[cfg(feature = "bench")]
        {
            std::thread_local! {
                static LOGGED: () = {
                    // SAFETY: reads only the calling thread's ID.
                    let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
                    tracing::info!(tid, role = $name, "GPU thread role");
                };
            }
            LOGGED.with(|_| {});
        }
    }};
}

#[cfg(feature = "aftermath")]
mod aftermath;
mod allocators;
mod anr;
mod ambient;
mod native_trials;
pub mod antilag;
mod askwhy;
mod barriers;
/// `JAXE_D3D_BG_IDLE`: the D3D12 runtime's background threads at idle priority.
mod bgidle;
mod bufobj;
pub mod bvh;
mod byteviews;
pub mod capture;
pub mod cardmem;
pub mod console;
#[cfg(feature = "diagnostics")]
mod constcheck;
pub mod copyback;
mod cullfirst;
mod copyheaps;
mod corona;
pub use indirect::set_reflection_grid;
pub use corona::set_flare_percent;
#[cfg(feature = "diagnostics")]
mod copystat;
pub mod dlss;
pub mod dlssfg;
pub mod ffx;
mod frame_lab;
pub mod frame_trace;
#[cfg(feature = "bench")]
pub mod producer_trace;
pub mod queue_trace;
pub mod frame_work;
mod gpu_cost;
pub use gpu_cost::prefer_native_compute;
pub mod framewaits;
pub mod fsr;
mod fsrfg;
pub mod heapfeed;
mod heaps;
mod hostmem;
mod made;
/// The programs translated with `JAXE_SHADER_OPT` bit 4096, named at a GPU failure.
mod minmax_watch;
#[cfg(feature = "diagnostics")]
pub mod mip_trace;
/// Streamed mip levels on the card, under handles (in the title's memory's place).
pub mod mips;
/// Live texture overrides for native mods (exported by the exe as `larp_texture_*`).
pub mod texture_override;
mod ownedslab;
pub mod pager;
/// What ends the host's render passes, counted.
#[cfg(feature = "diagnostics")]
mod passes;
#[cfg(feature = "diagnostics")]
pub mod passrec;
pub mod perflog;
pub mod pieces;
mod pix;
mod poolheap;
mod prof;
pub mod session;
/// Diagnostics: what each host descriptor shows, and those that show a destroyed object.
mod shows;
/// The title's freed view slots, held back from its pool while lists in flight can name them.
pub mod slotfree;
mod sparse;
mod stream_work;
mod submitzones;
/// Diagnostics: the slots a material's texture-index table names, by what each names.
#[cfg(feature = "diagnostics")]
pub mod tableslots;
mod texheap;
mod uploadjournal;
mod xefg;
pub mod xess;
#[cfg(feature = "diagnostics")]
pub use copystat::Counting;
pub mod descriptor;
pub mod device;
mod display_awake;
mod draw;
mod perf_flags;
pub use perf_flags::opt_fence_wait;
pub mod cardzones;
pub mod dxgi;
pub mod fence;
mod fillclose;
mod finals;
mod formatviews;
pub mod frame;
mod halves;
pub mod hdr;
mod host;
pub use host::character;
pub use host::screen_light::replay::{replay_depth, replay_light};
mod legacy_gpu;
pub mod rebar;
pub(crate) mod hudless;
pub use host::{note_title_window, set_cursor_wanted, set_on_close};
mod indirect;
mod flash;
mod lighting;
mod local_shadow;
mod lamp_trace;
mod lighting_probe;
pub use lighting_probe::set_lighting_ui;
pub mod list;
#[cfg(feature = "diagnostics")]
mod loopreport;
mod mesh_emu;
mod mesh_report;
mod mip_samples;
mod memory;
pub mod memory_saver;
mod nodof;
mod nr;
#[cfg(feature = "diagnostics")]
mod nullviews;
pub mod object;
pub mod overlay;
#[cfg(feature = "diagnostics")]
mod pickwatch;
mod paging;
mod fog;
mod headlights;
pub use headlights::set_headlight_hour;
pub use fog::{default_fog_percent, enable_fine_fog};
mod phone;
pub mod pipeline;
pub mod framewarp;
pub mod planes;
mod primitive;
pub mod query;
mod readers;
pub mod queue;
mod queues;
mod submitahead;
pub mod reflex;
pub mod regions;
mod residency;
pub mod resource;
pub mod root;
pub mod rootsize;
mod rt;
mod rtfast;
mod safecopy;
mod sampler;
pub mod screenshot;
pub mod shader_cache;
pub mod shader_replace;
mod shadow;
pub mod sharpen;
pub mod signature;
#[cfg(feature = "diagnostics")]
mod skinstat;
mod staging;
mod stall;
pub mod streamed;
pub mod tablefill;
pub mod texevents;
#[cfg(feature = "diagnostics")]
mod texlevels;
mod texture;
mod titleviews;
mod vmcalls;
mod watch;
pub mod wcdemand;
pub mod wcheap;
pub mod gpu_decode;
pub mod work;
#[cfg(feature = "diagnostics")]
mod writers;

pub use host::{
    alt_enter, ask_borderless, borderless_status, on_every_report, on_failure, on_frame_thread,
    on_hang, on_report, require_gameplay_device,
};
pub use hostmem::title_wc_heap;
pub use titleviews::title_memory_view;
/// For the runtime's changes of mapping (`jaxe-hle` xmem): `f`, a call
/// that maps (`unmap` false) or takes away (true) a view of title memory,
/// timed with our own memory-map calls in diagnostics builds.
pub fn mapping_call<T>(unmap: bool, f: impl FnOnce() -> T) -> T {
    let _zone = if unmap {
        jaxe_tracy::zone!("title memory: unmap a view")
    } else {
        jaxe_tracy::zone!("title memory: map a view")
    };
    vmcalls::timed(f, |_| {
        if unmap {
            vmcalls::Vm::Unmap
        } else {
            vmcalls::Vm::Map
        }
    })
}
/// The runtime's memory-map calls other than mapping a view into a
/// placeholder and taking one away ([`mapping_call`]).
#[derive(Clone, Copy)]
pub enum MappingCall {
    /// Splitting a placeholder around a range before mapping a view there,
    /// or joining the placeholders a range lies over.
    Split,
}
/// For the runtime's other memory-map calls: `f`, a call of kind `kind`,
/// timed with our own memory-map calls in diagnostics builds; `ok` says
/// whether it did what it was asked (a split that failed is counted apart).
pub fn mapping_call_of<T>(
    kind: MappingCall,
    f: impl FnOnce() -> T,
    ok: impl FnOnce(&T) -> bool,
) -> T {
    let _zone = match kind {
        MappingCall::Split => jaxe_tracy::zone!("title memory: split a placeholder"),
    };
    vmcalls::timed(f, |r| match kind {
        MappingCall::Split if ok(r) => vmcalls::Vm::Split,
        MappingCall::Split => vmcalls::Vm::SplitFailed,
    })
}
/// Diagnostics, for the runtime's changes of mapping: counts `n` under
/// `what` (0 scattered mappings, 1 their pages, 2 their runs of addresses
/// that follow one another, 3 pages mapped where they are shown already,
/// 4 placeholder splits not made as the range was known to be one
/// placeholder, 5 of those mappings failing all the same).
pub fn mapping_note(what: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_note(what, n);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (what, n);
}
/// Where a change of title memory's mapping comes from ([`mapping_change`]).
#[derive(Clone, Copy)]
pub enum MappingOrigin {
    /// `XMemMapPhysicalPages` called by `XMemMapPhysicalPagesScatter`, page
    /// by page.
    Scatter,
    /// `XMemMapPhysicalPages` called by the title, returning to `at`; the
    /// title's image is at `image` (0 unknown).
    Title { at: usize, image: usize },
}
/// Diagnostics: one change of title memory's mapping from `origin`, mapping
/// (`map`) or clearing `pages` pages.
pub fn mapping_change(origin: MappingOrigin, map: bool, pages: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_change(origin, map, pages);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (origin, map, pages);
}
pub use watch::{
    ViewShort, kernel_write_begins, kernel_wrote, title_memory_reading, title_memory_remapped,
    title_memory_remapping, title_memory_view_again, title_memory_view_call, title_memory_view_cut,
    title_memory_view_short,
};

/// Draws run on the host so far (the moving benchmark's "world reached" test, `jaxe_hle::benchfly`).
pub fn draws_so_far() -> u64 {
    draw::drawn()
}

mod reflection;
