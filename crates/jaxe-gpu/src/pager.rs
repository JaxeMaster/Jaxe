//! The layer's allocator of streamed memory, in place of the title's pager.
//!
//! **What it replaces.** The title's pager hands streamed resources
//! address ranges in two windows (A for the CPU, B for the GPU) and
//! maps pool pages under them with page-mapping calls on its own copy
//! queue. Here the windows are one
//! arena of ordinary title memory, write-watched like any plain reservation
//! (`crate::watch`), and nothing is mapped or unmapped in it: the
//! front end replaces the pager's entry points whole (`apps/jaxe`
//! `hooks::stream_pager`) and they call this module. `xmem_pager_init`
//! publishes the arena as both windows, so every address the title derives
//! from them (window B to A and back) is the arena address itself; the
//! title's own windows stay reserved and idle.
//!
//! **The arena.** A reservation of the window's size in the title's own
//! window's address range, made by the runtime as the title's plain
//! reservations are (`jaxe_hle` xmem `XMemVirtualAlloc`, registered in
//! `crate::regions`). Its pages are committed where the title's pager
//! mapped pool pages and decommitted where it unmapped them: a block's
//! first pages, as many as its chunk's size rounded to 64 KiB (the title
//! maps no more of a block), and a small page, at the hand-out; all of them
//! when the block or the emptied small page goes back to the free ones
//! (one a storage read still writes: when it leaves its rest). So what the
//! process has committed of the arena is what is handed out, and a title
//! or layer access to memory given back faults as it would on the console
//! once the unmap ran, where it read whatever the next owner wrote. The
//! layer's own reads of title memory at an address it holds from before a
//! release go through the kernel and fail there (`crate::safecopy`). Two
//! of its accesses come after the recording. The rectangle expansion
//! (`crate::draw`) reads its vertices at the submission: a streamed
//! buffer's only where a pipeline got no rectangle stage and its vertex
//! buffer is a piece (the pieces' line counts those reads). It reads a
//! piece's system copy with a copy that fails instead of faulting
//! (`crate::safecopy` `copy_known`): a page decommitted by then leaves the
//! rectangles zeroed and not drawn (counted in the pieces' line), and one
//! handed out again holds the next owner's bytes, as on the console. A
//! read-back's rows (`crate::host` `read_backs`) are written to the
//! address of the title's buffer object, which for a streamed buffer is
//! its piece's and no memory at all (`crate::pieces`).
//!
//! **The shapes.** As the title's pager hands them out:
//! - A chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to the block's size, from a buddy
//!   allocator over the arena's pages ([`Buddy`]); the lowest free address
//!   that fits is taken.
//! - A smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); a chunk of the CPU (a resource map's virtual chunk) and one of
//!   the GPU (a physical chunk) never share a page. The first run of free
//!   slots that fits is taken, in the lowest page that has one.
//! - A map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots: its page
//!   becomes a small page whose first `small_pages` slots stay handed out.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! the title's pager keeps it, under the title's own lock
//! (`g_xmem_pager_lock`, through the title's lock functions): a block adds
//! its chunk's size rounded to 64 KiB before the first allocation, a new small
//! page adds 64 KiB, a small page emptied takes it back. A map whose
//! whole-block reservation does not fit under `g_mem_stream_pool_budget` is refused and
//! sets `g_mem_stream_starved`; a new small page is refused when the
//! counter stands at the budget. The peak is kept. This module keeps its
//! own count from what it holds, for the frame line beside the title's.
//!
//! **The loan.** A budget [`lower_budget`] lowered holds the title to less
//! than its console gives it, and while the game runs the title copes by
//! its own means (its fit, its pressure levels). It cannot while it holds
//! the game until the streaming around a point is in (its streaming pause,
//! [`STREAMING_PAUSE`] of `g_sys_pause_q`): with the pool full of what it
//! may not give back, nothing it waits for can come in, and
//! `xmem_stream_pressure_frame_update_q` takes that for a deadlock. Once
//! the pool was refused at its highest pressure level with nothing to give
//! back three times, and the requests it watches neither fell in number
//! nor moved since its last look, it breaks into the debugger while the
//! pause is held: `int3`, exception 0x80000003 at title+0x2279daa in build
//! 1.0.2.1, with `al` = 2 (the pause byte) at the break (#1523). So in that
//! pause a hand-out the lowered budget refuses raises the budget instead
//! (a loan, [`Locked::lend`]): by what the hand-out needs and [`LOAN_STEP`]
//! more, up to a ceiling of the pool's use and the card's room under its
//! target, at most the title's own budget ([`loan_ceiling`]), which every
//! new look at the card in the pause may lower ([`Locked::pause_ceiling`]).
//! The ceiling bounds all the pool's growth in the pause: the budget the
//! title sees stands at most at it, never under the use ([`Locked::settle`]),
//! so a hand-out under the lowered budget and the title's own reservations
//! from the pool are held to the card's room too. The budget is settled so as
//! a hand-out starts, again before each of its loans, and as a hand-out or a
//! release ends: a loan is decided against the very ceiling the budget was
//! just held to, and the title gets its lock back with the budget held to the
//! last look read. A look that comes between two hand-outs or releases is
//! taken at the next. With no figures of the card nothing is lent and
//! nothing held. A map refused after its loans (a
//! later chunk that finds no room, the arena not open) takes them back
//! ([`Locked::unlend`]): only what is handed out stays lent. Once the pause
//! is over the budget goes back to the lowered one at every hand-out and
//! release: at once where the pause held it under, with the use where it
//! lent past ([`repaid`]), never under the use.
//!
//! **The GPU side.** Nothing of the arena is on the card: a buffer whose
//! memory lies in it has a piece of the layer's buffers (`crate::pieces`),
//! made from its bytes there and released when the memory comes back here
//! (a block, a small page's slots), and the ray-tracing structures named
//! in that memory end with it (`crate::rt::released`). Mip levels hold no
//! range of the arena: they are held under handles (`crate::mips`). A
//! loaded texture's bytes come with its chunk and go to the card under a
//! handle at the place; the pages that hold nothing else stay handed out
//! and committed, their content given up (`crate::streamed::placed`). Where
//! the title's pager would have unmapped pages of window B, the texture
//! events hear it (`crate::texevents::unmapped`).
//!
//! **Reads in flight.** The title's pager counts a block's users: a storage
//! read into a block holds it from its enqueue to its batch's poll, so a
//! block released meanwhile is not handed out again until the read is done.
//! Here a block or an emptied small page that a read the layer serves still
//! writes ([`install`]'s question, answered by the storage queue) rests
//! until it does not, and is looked at again before the next block is taken.
//! Of a small page that others still hold only the slots being written rest,
//! and are looked at again when no page has the slots a hand-out wants
//! (after vodka #4232 by v8816 and larp #368 by ExzoTikStyle,
//! GPL-3.0-or-later).
//! The title's count leaves at the release, as the title's does.
//!
//! **Checks.** A wrong hand-out corrupts memory silently. Every hand-out is
//! taken from free space only, so two live ones cannot overlap; every
//! release is checked against what is live there (a block of that shape, or
//! slots all handed out), and one that does not match is refused and said
//! loudly ([`breach`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give
    /// it (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the peak of the used
    /// count (eight bytes).
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: [`CATEGORIES`] budgets of eight
    /// bytes each.
    pub categories: usize,
    /// `g_sys_pause_q`, the title's pause reasons (a byte), of which
    /// [`STREAMING_PAUSE`] is the one the loan goes by; 0: none known (no
    /// loan).
    pub pause: usize,
}

/// The bit of `g_sys_pause_q` held while the title holds the game until
/// the streaming around a point is in (module comment, **The loan**).
/// `sys_pause_update_q` holds a bit for each kind of pause request held,
/// bit 1 for kind 2, and the title makes a request of kind 2 at one site
/// only: the wait for the streaming around a point, while some of what it
/// counts there is not in.
pub const STREAMING_PAUSE: u8 = 1 << 1;

/// The least a loan raises the budget by past what its hand-out needs: room
/// for the next hand-outs of the same wait, and for the title's own
/// reservations from the pool (its jobs' pages, which it refuses itself at
/// the budget) without a loan each.
const LOAN_STEP: u64 = 64 << 20;

/// Extra pool budget lent while the title is on a pause menu, the map, or a
/// front-end screen while in the world (`jaxe_hle::mousehook`), where world
/// eviction is paused.
const MENU_LOAN: u64 = 384 << 20;

/// The title's streaming categories, each with a budget of its own.
const CATEGORIES: usize = 10;

/// Where the title keeps the allocator's lock and counters ([`install`]).
static TITLE: OnceLock<Title> = OnceLock::new();
/// The pool budget the launch asked for, in bytes; 0 for the title's own
/// ([`install`], [`lower_budget`]).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// The title's own pool budget and the one [`lower_budget`] lowered it to,
/// in bytes; both 0 while the title's stands (nothing is lent).
static OWN: AtomicU64 = AtomicU64::new(0);
static LOWERED: AtomicU64 = AtomicU64::new(0);
/// The most the pool may hold in the title's streaming pause held now
/// ([`Locked::pause_ceiling`]), set at the pause's first hand-out or
/// release with figures of the card; 0 while none is set in one.
static CEILING: AtomicU64 = AtomicU64::new(0);
/// The count of looks at the card ([`crate::cardmem::room`]) that
/// [`CEILING`] was last set at.
static CEILING_LOOK: AtomicU64 = AtomicU64::new(0);
/// Loans made since the start ([`Locked::lend`]).
static LOANS: AtomicU64 = AtomicU64::new(0);
/// What was said in the streaming pause held now ([`SAID_LENT`],
/// [`SAID_HELD`], [`SAID_MENU_LENT`]), each once a pause; cleared as it ends.
static PAUSE_SAID: AtomicU8 = AtomicU8::new(0);
const SAID_LENT: u8 = 1;
const SAID_HELD: u8 = 2;
const SAID_MENU_LENT: u8 = 4;

static MENU_PAUSED: OnceLock<fn() -> bool> = OnceLock::new();
static MENU_LOOKED: AtomicU64 = AtomicU64::new(0);
static MENU_LOOKED_PAUSED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static MENU_LOOKED_FROM: OnceLock<std::time::Instant> = OnceLock::new();
#[cfg(test)]
static TEST_MENU_PAUSED: AtomicU8 = AtomicU8::new(0);

/// Registers the probe for whether the title is on a pause menu, the map,
/// or a front-end screen while in the world (`jaxe_hle::mousehook`).
pub fn set_menu_paused_probe(probe: fn() -> bool) {
    let _ = MENU_PAUSED.set(probe);
}

/// Whether the title is on a pause menu or map (asked at most every 200 ms).
fn menu_paused_now() -> bool {
    #[cfg(test)]
    match TEST_MENU_PAUSED.load(Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    let Some(probe) = MENU_PAUSED.get() else {
        return false;
    };
    let ms = MENU_LOOKED_FROM
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1;
    let last = MENU_LOOKED.load(Relaxed);
    if last != 0 && ms < last + 200 {
        return MENU_LOOKED_PAUSED.load(Relaxed);
    }
    MENU_LOOKED.store(ms, Relaxed);
    let paused = probe();
    MENU_LOOKED_PAUSED.store(paused, Relaxed);
    paused
}
/// Whether a storage read the layer serves, not finished, writes `[at, at +
/// len)` (`jaxe_hle` dstorage `destination_in_flight`).
static IN_FLIGHT: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The length of the reservation [`open`] was given, which the title is told as its windows'
/// size (the arena is its whole 64 KiB pages).
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Whether any of `[at, at + len)` lies in the address range of streamed memory: the
/// reservation published as the pager's windows, `[base, base + its size)` as the title tests
/// an address against them (false before [`open`]). No buffer of `crate::rt` that holds
/// ray-tracing structures has a card range that meets it, so a structure's card address is
/// never a prebuilt structure's title address, nor an address the title would rebase as one
/// of its windows'.
pub(crate) fn meets_window(at: u64, len: u64) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed) as u64, RESERVED.load(Relaxed) as u64);
    size != 0 && at < base + size && base < at.saturating_add(len.max(1))
}

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub(crate) fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The front end replaced the pager's entry points; `title` is where the
/// title keeps its lock and counters, `in_flight` whether a storage read
/// still writes a range, `budget` the pool budget the launch asked for in
/// place of the title's ([`lower_budget`]). Call before the title runs.
pub fn install(title: Title, in_flight: fn(usize, usize) -> bool, budget: Option<u64>) {
    let _ = TITLE.set(title);
    let _ = IN_FLIGHT.set(in_flight);
    ASKED.store(budget.unwrap_or(0), Relaxed);
}

/// The budget the launch asked for (`jaxe run --stream-budget`) takes
/// the place of the title's, with the category budgets lowered in its
/// ratio.
///
/// The title's budgets are constants its graphics init sets by the console
/// it sees (`xmem_set_stream_budgets`: the pool's and one for each
/// category), sized for a console's memory; it asks the system nothing.
/// The card's memory the layer takes for streamed textures and buffers
/// follows what the title streams, so a card with less memory than the
/// console needs the title to stream less, and the budgets are the title's
/// own means for that: its fit lowers the level caps of the lowest
/// priority owners of a category that is over its budget, and a hand-out
/// past the pool's is refused. Lowering the pool's alone would refuse
/// loads without telling the fit what to thin, hence the categories.
///
/// Called from [`open`]: the title's init calls the pager's init right
/// after it has set the budgets and has read the pool's for nothing but
/// that call's arguments, and no hand-out comes before it. A budget is a
/// multiple of 64 KiB, as the title counts its use (a small page is
/// refused where the use equals the budget). Only lower: one at or above
/// the title's leaves the title's.
fn lower_budget() {
    let t = title();
    // SAFETY: the title's pool budget, eight bytes in its mapped image.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    let mut asked = ASKED.load(Relaxed) & !0xFFFF;
    let host = crate::host::host();
    let shared = crate::host::intel::shared_memory();
    // A UMA carve-out is neither a physical VRAM cap nor a VRAM profile.
    // Zero lets the existing worker adjust categories on the live budget.
    let physical = if shared { 0 } else {
        crate::cardmem::auto::pool_capacity(host.map_or(0, |h| h.adapter_memory()))
    };
    // Preserve native detail on roomy cards until pressure actually occurs.
    // The worker still uses the console floor when shrinking and recovering.
    if asked == 0 && auto::on() && own != 0 {
        let native = own & !0xFFFF;
        asked = if physical >= 14 << 30 && crate::cardmem::auto::enabled()
            && std::env::var_os("JAXE_STREAM_FLOOR_MB").is_none()
        {
            native
        } else {
            auto::floor(native)
        };
        let process = crate::cardmem::figures().map_or(0, |f| f.budget);
        let cap = if shared {
            let Some(cap) = shared_cap(process) else {
                tracing::warn!("Intel UMA has no usable DXGI budget, leaving the title pool unchanged");
                return;
            };
            tracing::info!(budget_mb = process >> 20, cap_mb = cap >> 20,
                "Intel UMA streaming category limit");
            cap
        } else if crate::legacy_gpu::stream() && std::env::var_os("JAXE_STREAM_FLOOR_MB").is_none() {
            legacy_start_cap(physical, process)
        } else {
            small_card_cap(physical, process)
        };
        if cap < asked {
            tracing::info!(
                card_mb = physical >> 20,
                from_mb = asked >> 20,
                to_mb = cap >> 20,
                "streamed memory: applying the starting limit"
            );
            asked = cap;
        }
    }
    if asked == 0 {
        return;
    }
    if own != 0 && asked >= own & !0xFFFF && auto::on() {
        for i in 0..CATEGORIES {
            // SAFETY: as below.
            CATEGORY_OWN[i].store(
                unsafe { ((t.categories + i * 8) as *const u64).read_volatile() },
                Relaxed,
            );
        }
        OWN.store(own, Relaxed);
        LOWERED.store(asked, Relaxed);
        start_management(own, asked, physical);
        return;
    }
    if own == 0 || asked >= own {
        tracing::warn!(
            asked_mb = asked >> 20,
            title_mb = own >> 20,
            "streamed memory: the budget asked for (--stream-budget) is not below the title's, which stays"
        );
        return;
    }
    let mut categories = [[0u64; 2]; CATEGORIES];
    for (i, c) in categories.iter_mut().enumerate() {
        let at = (t.categories + i * 8) as *mut u64;
        // SAFETY: the title's ten budgets, eight bytes each, in its mapped
        // image; its init thread is in the pager's init and nothing reads
        // them before a hand-out.
        unsafe {
            c[0] = at.read_volatile();
            c[1] = scaled(c[0], asked, own);
            at.write_volatile(c[1]);
        }
    }
    // SAFETY: the title's pool budget, as above.
    unsafe { (t.budget as *mut u64).write_volatile(kept_total(asked, own)) };
    OWN.store(own, Relaxed);
    LOWERED.store(asked, Relaxed);
    for (i, c) in categories.iter().enumerate() {
        CATEGORY_OWN[i].store(c[0], Relaxed);
    }
    start_management(own, asked, physical);
    let mb = |i: usize| {
        categories
            .iter()
            .map(|c| format!("{:.1}", c[i] as f64 / 1048576.0))
            .collect::<Vec<_>>()
            .join(", ")
    };
    tracing::info!(
        "streamed memory: the title's pool budget from {} MB to {} MB (category target {} MB), its category budgets from {} MB to {} MB",
        own >> 20,
        kept_total(asked, own) >> 20,
        asked >> 20,
        mb(0),
        mb(1)
    );
}

/// `JAXE_STREAM_KEEP_TOTAL=1`: the title's total pool budget is never set under its own; only the category
/// budgets are lowered (and moved by `JAXE_STREAM_AUTO`). The total pool also admits loads that category fitting
/// cannot discard (what the phone's screen and a map need to finish opening): lowered, near the card's target
/// those were refused and the phone's screen stayed black until the world gave pages back (issue #94). From
/// victory-bogdy V2.4 `pager.rs` (GPL-3.0-or-later). The AMD launcher enables it for automatic streaming.
fn keep_total() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("JAXE_STREAM_KEEP_TOTAL").map_or_else(
            |_| (crate::legacy_gpu::stream() || crate::host::intel::shared_memory()) && auto::on(),
            |v| matches!(v.trim(), "1" | "on" | "true"),
        );
        if on {
            tracing::info!("streamed memory: the title's total pool budget is kept, categories alone lowered (JAXE_STREAM_KEEP_TOTAL)");
        }
        on
    })
}

/// The pool budget to write for `v`: with [`keep_total`], never under the title's `own` (0: not known yet).
fn kept_total(v: u64, own: u64) -> u64 {
    if keep_total() { v.max(own & !0xFFFF) } else { v }
}

#[test]
fn kept_total_without_switch_is_unchanged() {
    // The switch is read from the environment once; unset in tests.
    assert_eq!(kept_total(3600 << 20, 6236 << 20), 3600 << 20);
}

pub(crate) fn in_stream_pause() -> bool {
    auto::in_pause()
}

// Begin with the existing RX 5000 pacing of 300 MiB per GiB, still bounded
// by the current DXGI budget. Leave the automatic controller enabled so
// sustained spare memory can restore detail. Never shrink small UI categories.
fn legacy_start_cap(physical: u64, process: u64) -> u64 {
    let cap = small_card_cap(physical, process);
    if physical == 0 || physical > 8 << 30 { return cap; }
    cap.min((physical / 1024 * 300) & !0xffff)
}

#[test]
fn legacy_streaming_reserves_mesh_room_and_allows_recovery() {
    for (gb, mb) in [(4, 1200), (6, 1800), (8, 2400)] {
        let physical = gb << 30;
        let floor = legacy_start_cap(physical, physical);
        assert_eq!(floor, mb << 20);
        let pool = SmallPool::new(5 << 30, floor, physical);
        assert!(pool.ceiling > floor && pool.ceiling <= physical / 3);
        assert_eq!(scaled(64 << 20, floor, 5 << 30), 64 << 20);
    }
    assert_eq!(legacy_start_cap(8 << 30, 3 << 30), 1536 << 20);
    assert_eq!(legacy_start_cap(16 << 30, 0), u64::MAX);
}

// Use the process budget even on UMA devices advertising just 128 MiB of
// dedicated memory. A missing measurement must never shrink the pool to zero.
fn shared_cap(process: u64) -> Option<u64> {
    let aligned = (process / 3) & !0xFFFF;
    (aligned != 0).then_some(aligned)
}

// A GPU allocation on UMA also consumes system memory. Keep room for the
// rest of the process and let pending uploads and FG consume their usual reserve.
fn shared_target(target: u64, used: u64, headroom: Option<(u64, u64)>) -> u64 {
    let Some((ram, commit)) = headroom else { return target.min(used) };
    target.min(used.saturating_add(ram.min(commit)).saturating_sub(1 << 30))
}

#[test]
fn intel_uma_uses_process_budget_and_checks_ram_and_commit_separately() {
    let gib = 1u64 << 30;
    assert_eq!(small_card_cap(128 << 20, 6 * gib), (128 << 20) / 3 & !0xffff);
    assert_eq!(shared_cap(6 * gib), Some(2 * gib));
    assert_eq!(shared_cap(0), None);
    assert_eq!(shared_cap(65535), None);
    assert_eq!(shared_target(6 * gib, 2 * gib, None), 2 * gib);
    for free in [(gib, 8 * gib), (8 * gib, gib)] {
        assert_eq!(shared_target(6 * gib, 2 * gib, Some(free)), 2 * gib);
    }
    assert_eq!(shared_target(6 * gib, 2 * gib, Some((8 * gib, 9 * gib))), 6 * gib);
}

fn is_small_card(physical: u64) -> bool {
    physical != 0 && physical < 10 << 30
}

fn use_pool_worker(auto_on: bool, physical: u64) -> bool {
    auto_on && !is_small_card(physical)
}

fn auto_ceiling(own: u64, floor: u64, physical: u64) -> u64 {
    let own = own & !0xFFFF;
    if physical == 0 || physical >= (14 << 30) {
        return own;
    }
    (physical / 3).max(floor).min(own) & !0xFFFF
}

fn start_management(own: u64, asked: u64, physical: u64) {
    if use_pool_worker(auto::on(), physical) {
        let floor = auto::floor(asked);
        auto::start(own, floor, auto_ceiling(own, floor, physical));
    } else if crate::cardmem::auto::enabled() && auto::on() {
        let pool = SmallPool::new(own, asked, physical);
        tracing::info!(
            floor_mb = asked >> 20, ceiling_mb = pool.ceiling >> 20,
            "adaptive VRAM: bounded streaming categories"
        );
        *SMALL_POOL.lock().unwrap_or_else(|e| e.into_inner()) = Some(pool);
    } else if is_small_card(physical) && auto::on() {
        tracing::info!(
            card_mb = physical >> 20,
            pool_mb = asked >> 20,
            "streamed memory: card under 10 GB keeps a fixed pool budget (JAXE_STREAM_AUTO does not grow it)"
        );
    }
}

/// Categories of 64 MiB or less keep the title's budget: on Series S categories 5..8 are
/// 16, 8, 16 and 1 MiB, and on Series X categories 5..8 are 64, 8, 64 and 1 MiB (while the
/// five world categories are 80..1855 MiB on both). Lowered with the pool, they starved what
/// the map and the interface stream, causing a map that never finished loading (found by
/// upstream, its issue 376), for very little memory saved.
const SMALL_CATEGORY: u64 = 64 << 20;

/// Category budget `c` in the pool's ratio `to / own`; a small one ([`SMALL_CATEGORY`]) as it is.
fn scaled(c: u64, to: u64, own: u64) -> u64 {
    if c <= SMALL_CATEGORY || own == 0 {
        return c;
    }
    ((u128::from(c) * u128::from(to) / u128::from(own)) as u64) & !0xFFFF
}

/// The most a managed pool starts at on a card with under 10 GiB of its own memory: a third of that or of the
/// process's card budget, whichever is less (at least a quarter of physical memory up to 1536 MiB, so a transient
/// low process budget cannot crush an 8 GB card into a mosaic). Unknown or a larger card: no cap. The class is by
/// the card's physical memory, not the budget, which moves with other programs.
fn small_card_cap(physical: u64, process: u64) -> u64 {
    if !is_small_card(physical) {
        return u64::MAX;
    }
    let base = if process == 0 {
        physical
    } else {
        process.min(physical)
    };
    let floor = (physical / 4).min(1536 << 20);
    (base / 3).max(floor).min(physical / 3) & !0xFFFF
}

/// The title's own category budgets, kept for [`auto`]'s rescaling.
static CATEGORY_OWN: [AtomicU64; CATEGORIES] = [const { AtomicU64::new(0) }; CATEGORIES];

// The small-card policy runs on the one-second memory sample. This lets a
// budget refusal request growth before that same sample can reduce quality.
// Only start_management installs one, after all category budgets are saved.
static SMALL_POOL: Mutex<Option<SmallPool>> = Mutex::new(None);

struct SmallPool {
    floor: u64,
    ceiling: u64,
    full: u8,
    tight: u8,
    cooldown: u8,
}

impl SmallPool {
    const STEP: u64 = 128 << 20;
    const RESERVE: u64 = 512 << 20;

    fn new(own: u64, floor: u64, physical: u64) -> Self {
        // Keep the process-budget cap at launch. Earn at most another
        // 512 MiB, never beyond the title or a third of physical memory.
        let ceiling = auto_ceiling(own, floor, physical).min(floor + (512 << 20));
        Self { floor, ceiling, full: 0, tight: 0, cooldown: 0 }
    }

    /// Whether a budget refusal can wait for growth. Arena misses and
    /// failures at the native total always remain visible to the controller.
    fn adjust(&mut self, spare: Option<u64>, room: u64, budget: u64, fg: u64) -> bool {
        self.adjust_pending(spare, room, budget, fg, crate::cardmem::pending_textures())
    }

    fn adjust_pending(&mut self, spare: Option<u64>, room: u64, budget: u64, fg: u64, pending: u64) -> bool {
        let Some(spare) = spare else {
            self.full = 0;
            self.tight = 0;
            return false;
        };
        let now = LOWERED.load(Relaxed);
        let tight = spare <= fg;
        // A refusal at the title's original total cannot be fixed by giving
        // the world categories a larger share of that same total.
        let can_grow = room == 0 && (budget == 0 || !keep_total());
        let growing = can_grow && now < self.ceiling && self.cooldown == 0
            // Pending texture blocks can delay growth, never force a shrink.
            && spare.saturating_sub(pending) >= Self::RESERVE + Self::STEP + fg
            && (budget != 0 || auto::pool_used().saturating_add(Self::STEP) >= now);
        self.cooldown = self.cooldown.saturating_sub(1);
        self.full = if growing { self.full + 1 } else { 0 };
        self.tight = if tight { self.tight.saturating_add(1) } else { 0 };
        let to = if self.tight >= 2 && now > self.floor {
            self.cooldown = 16;
            self.tight = 0;
            now.saturating_sub(Self::STEP).max(self.floor)
        } else if self.full >= 5 {
            self.full = 0;
            (now + Self::STEP).min(self.ceiling)
        } else {
            now
        };
        if to != now {
            auto::rescale(OWN.load(Relaxed), to);
            LOWERED.store(to, Relaxed);
            tracing::info!(
                from_mb = now >> 20, to_mb = to >> 20, spare_mb = spare >> 20,
                fg_reserve_mb = fg >> 20, room, budget,
                "adaptive VRAM: streaming category target changed"
            );
        }
        growing
    }
}

pub(crate) fn adjust_small_pool(spare: Option<u64>, room: u64, budget: u64) -> bool {
    let mut pool = SMALL_POOL.lock().unwrap_or_else(|e| e.into_inner());
    pool.as_mut().is_some_and(|p| p.adjust(spare, room, budget, crate::cardmem::auto::fg_reserve()))
}

/// `JAXE_STREAM_AUTO=1`: the lowered pool budget moves while the game runs,
/// by the card's memory. Up toward the title's own while the card has
/// [`auto::HEADROOM`] to spare under its target, down by at least what it is
/// over (the title's own pager then frees as its use falls, `repaid`), never
/// under the configured pressure floor. A size fixed at launch was either too small for a
/// card with room (fewer textures, more streaming work each frame) or too
/// large for one shared with other programs.
mod auto {
    use super::*;

    pub(super) const STEP: u64 = 256 << 20;
    pub(super) const HEADROOM: u64 = 2 << 30;
    pub(super) const GROW_TICKS: u32 = 5;
    // Only the active pool manager sets this. Fixed pools and manual
    // budgets never suppress a signal of starvation.
    pub(super) static GROWING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    const TICK: std::time::Duration = std::time::Duration::from_secs(2);

    pub(super) fn on() -> bool {
        ASKED.load(Relaxed) == 0 && std::env::var("JAXE_STREAM_AUTO")
            .map_or_else(|_| crate::cardmem::auto::enabled()
                || (crate::host::intel::shared_memory() && crate::cardmem::auto::requested()),
                |v| matches!(v.trim(), "1" | "on"))
    }

    /// The normal floor: `JAXE_STREAM_FLOOR_MB` (the launcher's: 3600 for Series X, where 2000 left ground
    /// and trees missing, 2000 for Series S), at most `start`; else `start`.
    pub(super) fn floor(start: u64) -> u64 {
        std::env::var("JAXE_STREAM_FLOOR_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .or_else(|| (crate::cardmem::auto::enabled() || crate::host::intel::shared_memory()).then(|| match crate::console::current() {
                crate::console::Console::SeriesS => 2000,
                crate::console::Console::SeriesX => 3600,
            }))
            .map_or(start, |mb| (mb << 20).min(start))
            & !0xFFFF
    }

    /// Below the normal floor, recover texture detail with less spare memory than
    /// growing beyond it requires. The caller still requires five consecutive ticks.
    #[derive(Default)]
    pub(super) struct Pressure {
        over: u8,
    }

    impl Pressure {
        pub(super) fn adjust(&mut self, now: u64, floor: u64, low: u64, used: u64, target: u64, paused: bool) -> u64 {
            if paused || target == 0 || used <= target {
                self.over = 0;
            } else {
                self.over = self.over.saturating_add(1);
            }
            if paused || target == 0 {
                return now;
            }
            if self.over >= 2 {
                return now.saturating_sub(STEP).max(low);
            }
            if now < floor && target.saturating_sub(used) >= HEADROOM / 2 {
                return (now + STEP).min(floor);
            }
            now
        }
    }

    /// The next pool budget from `now`, with the pool's `pool_used` and the card's `used` and `target`: down by the
    /// card's overshoot and a step while the card is over its target (never under `floor`); up a step only while the
    /// pool is full (the title waits for room, the world loads late) and the card has [`HEADROOM`] to spare, never
    /// over the title's `own`; else as it is.
    pub(super) fn next(
        now: u64,
        own: u64,
        floor: u64,
        pool_used: u64,
        used: u64,
        target: u64,
    ) -> u64 {
        let floor = floor.min(own);
        let to = if used > target {
            now.saturating_sub(used - target + STEP).max(floor)
        } else if pool_used + STEP >= now && used + HEADROOM < target {
            (now + STEP).min(own)
        } else {
            now
        };
        to & !0xFFFF
    }

    /// The pool's use as the title counts it (read without its lock: a figure a step may be off by a hand-out).
    pub(super) fn pool_used() -> u64 {
        // SAFETY: the title's counter, eight bytes in its mapped image.
        unsafe { (title().used as *const u64).read_volatile() }
    }

    /// Category budgets in the pool's new ratio to the title's own.
    pub(super) fn rescale(own: u64, to: u64) {
        let t = title();
        for (i, c) in CATEGORY_OWN.iter().enumerate() {
            let v = scaled(c.load(Relaxed), to, own);
            // SAFETY: the title's category budgets, eight bytes each in its
            // image; an aligned store the title's fit reads whole.
            unsafe { ((t.categories + i * 8) as *mut u64).write_volatile(v) };
        }
    }

    pub(super) fn in_pause() -> bool {
        let streaming = TITLE.get().is_some_and(|t| {
            // SAFETY: the title's pause reasons, a byte in its mapped image.
            t.pause != 0 && unsafe { (t.pause as *const u8).read_volatile() } & STREAMING_PAUSE != 0
        });
        streaming || menu_paused_now()
    }

    pub(super) fn start(own: u64, floor: u64, ceiling: u64) {
        if !on() || own == 0 {
            return;
        }
        // Only automatic budgets may dip below the launch floor. Zero disables it.
        let low = std::env::var("JAXE_STREAM_PRESSURE_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .or_else(|| (crate::cardmem::auto::enabled()
                && std::env::var_os("JAXE_STREAM_FLOOR_MB").is_none()).then_some(3000))
            .filter(|&mb| mb >= 3000 && ASKED.load(Relaxed) == 0)
            .map_or(floor, |mb| mb.saturating_mul(1 << 20).min(floor));
        tracing::info!(
            own_mb = own >> 20,
            floor_mb = floor >> 20,
            pressure_floor_mb = low >> 20,
            ceiling_mb = ceiling >> 20,
            start_mb = LOWERED.load(Relaxed) >> 20,
            "streamed memory: the pool budget follows the card's memory (JAXE_STREAM_AUTO)"
        );
        let _ = std::thread::Builder::new().name("jaxe-stream-auto".into()).spawn(move || {
            let mut full_ticks: u32 = 0;
            let mut pressure = Pressure::default();
            loop {
                std::thread::sleep(TICK);
                let Some(f) = crate::cardmem::figures() else {
                    GROWING.store(false, Relaxed);
                    pressure = Pressure::default();
                    full_ticks = 0;
                    continue;
                };
                let now = LOWERED.load(Relaxed);
                let shared = crate::host::intel::shared_memory();
                let target = if shared {
                    shared_target(f.target(), f.used, crate::host::memory_headroom())
                        .saturating_sub(crate::cardmem::auto::fg_reserve())
                } else if crate::cardmem::auto::enabled() {
                    f.target().saturating_sub(crate::cardmem::auto::fg_reserve())
                } else {
                    f.target()
                };
                // Recheck the live UMA budget before any growth. A vanished
                // budget freezes the worker, including its consecutive-growth count.
                let ceiling = if shared {
                    ceiling.min(shared_cap(f.budget).unwrap_or(now)).max(floor)
                } else { ceiling };
                let candidate = if target == 0 || in_pause() {
                    pressure = Pressure::default();
                    now
                } else if low < floor && (now < floor || (now == floor && f.used > target)) {
                    pressure.adjust(now, floor, low, f.used, target, in_pause())
                } else {
                    pressure = Pressure::default();
                    next(now, ceiling, floor, pool_used(), f.used, target)
                };
                // A transient reservation can postpone growth. Never shrink
                // the pool or raise the pressure tier on unconfirmed use.
                let growing = candidate > now && !in_pause()
                    && !crate::cardmem::auto::block_pool_growth()
                    && match crate::cardmem::pending_textures() {
                        0 => true,
                        bytes => f.used.saturating_add(bytes).saturating_add(HEADROOM) < target,
                    };
                GROWING.store(growing, Relaxed);
                let to = if candidate < now {
                    full_ticks = 0;
                    candidate
                } else if growing {
                    full_ticks += 1;
                    if full_ticks < GROW_TICKS {
                        continue;
                    }
                    full_ticks = 0;
                    candidate
                } else {
                    full_ticks = 0;
                    continue;
                };
                rescale(own, to);
                LOWERED.store(to, Relaxed);
                if to >= ceiling {
                    GROWING.store(false, Relaxed);
                }
                tracing::info!(
                    from_mb = now >> 20,
                    to_mb = to >> 20,
                    card_used_mb = f.used >> 20,
                    card_target_mb = target >> 20,
                    "streamed memory: pool budget moved with the card's memory (JAXE_STREAM_AUTO)"
                );
            }
        });
    }
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
pub fn open(base: usize, len: usize) {
    let pages = (len / PAGE) as u32;
    RESERVED.store(len, Relaxed);
    ARENA[0].store(base, Relaxed);
    ARENA[1].store(pages as usize * PAGE, Relaxed);
    *state() = Some(State::new(base, pages));
    lower_budget();
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        "streamed memory: the layer's allocator serves the pager's hand-outs from this arena (both of the pager's \
         windows)"
    );
    // A structure buffer made before the range was known may meet it (counted).
    crate::rt::window_opened(base as u64, len as u64);
}

/// The arena of `len` bytes could not be reserved: the pager's windows
/// stay unset (said).
pub fn not_reserved(len: usize) {
    tracing::error!(
        len = format_args!("{len:#x}"),
        "streamed memory: the arena could not be reserved; the pager's windows stay unset"
    );
}

fn title() -> &'static Title {
    TITLE
        .get()
        .expect("the allocator is installed before the title runs")
}

/// The title's lock, held while this lives.
struct Locked(&'static Title);

impl Locked {
    fn take() -> Locked {
        let t = title();
        // SAFETY: the title's lock function on its lock, as its pager calls it.
        let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
        lock(t.lock);
        Locked(t)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: as above.
        let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
        unlock(self.0.lock);
    }
}

impl Locked {
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn starve(&self) {
        // SAFETY: the title's flag, a byte in its image.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&self) {
        let used = self.used();
        // SAFETY: the title's peak, eight bytes in its image.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
    fn set_budget(&self, v: u64) {
        let v = kept_total(v, OWN.load(Relaxed));
        // SAFETY: the title's pool budget, eight bytes in its image; the
        // title reads it under the lock this holds (its own reservations
        // from the pool, `xmem_pool_reserve_q`, take the same lock).
        unsafe { (self.0.budget as *mut u64).write_volatile(v) }
    }
    /// Whether the title holds its streaming pause ([`STREAMING_PAUSE`]);
    /// never with `JAXE_STREAM_LOAN=0` ([`stream_loan_on`]), which leaves
    /// the lowered budget as before the loan.
    fn streaming_pause(&self) -> bool {
        if !stream_loan_on() {
            return false;
        }
        // SAFETY: the title's pause reasons, a byte in its image, written
        // under the title's own lock of its pause requests: a read without
        // it sees the byte before or after a change, either of which is a
        // state the title was in.
        self.0.pause != 0
            && unsafe { (self.0.pause as *const u8).read_volatile() } & STREAMING_PAUSE != 0
    }

    /// Whether the title is on a pause menu, map, or front-end screen while in
    /// the world; never with `JAXE_STREAM_LOAN=0` ([`stream_loan_on`]).
    fn menu_paused(&self) -> bool {
        stream_loan_on() && menu_paused_now()
    }

    /// A hand-out of `asked` bytes does not fit under the budget as the
    /// hand-out's settle left it. The budget is settled again first
    /// ([`Locked::settle`]): a look at the card or a change of the pause
    /// since then is taken before anything is decided, and a loan is decided
    /// against the very ceiling that settle held the budget to, never with
    /// the budget over it (review on #2203). Then true where the hand-out fits
    /// under the budget so settled; in the title's streaming pause or menu/map
    /// pause, true where the budget is raised to fit it ([`loan`]); false
    /// (the hand-out is refused) outside those pauses, where no budget was
    /// lowered, or where it would not fit under the pause's ceiling.
    fn lend(&self, asked: u64) -> bool {
        #[cfg(test)]
        tests::at_lend();
        let pause = self.settle();
        let Some(need) = self.used().checked_add(asked) else {
            return false;
        };
        if need <= self.budget() {
            return true;
        }
        let mb = |b: u64| b >> 20;
        let (ceiling, menu, room) = match pause {
            Pause::Off => return false,
            Pause::Streaming { ceiling, room } => (ceiling, false, room),
            Pause::Menu { ceiling } => (ceiling, true, 0),
        };
        let Some(to) = loan(self.used(), asked, self.budget(), ceiling) else {
            return false;
        };
        if menu {
            if PAUSE_SAID.fetch_or(SAID_MENU_LENT, Relaxed) & SAID_MENU_LENT == 0 {
                tracing::info!(
                    budget_mb = mb(self.budget()),
                    ceiling_mb = mb(ceiling),
                    "streamed memory: the title is on a menu or the map with its pool full at {} MB: hand-outs past \
                     the budget are lent up to {} MB",
                    mb(self.used()),
                    mb(ceiling)
                );
            }
        } else if PAUSE_SAID.fetch_or(SAID_LENT, Relaxed) & SAID_LENT == 0 {
            tracing::info!(
                budget_mb = mb(self.budget()),
                own_mb = mb(OWN.load(Relaxed)),
                card_room_mb = mb(room),
                "streamed memory: the title holds the game for the streaming around a point and its pool is full at \
                 {} MB: hand-outs past the budget are lent in this pause up to {} MB, its use and the card's room \
                 (so that it does not take the pool for deadlocked)",
                mb(self.used()),
                mb(ceiling)
            );
        }
        self.set_budget(to);
        LOANS.fetch_add(1, Relaxed);
        true
    }

    /// The most the pool may hold in the title's streaming pause
    /// ([`loan_ceiling`]), by the card's `room` at the `look` a settle took
    /// ([`crate::cardmem::room`]): set at the pause's first hand-out or
    /// release with figures of the card, then at every new look lowered to
    /// what that look gives with the use then, never raised and never under
    /// the use. A ceiling of one look would not see the room fall as the
    /// card's other memory grows over a long pause. Taking a look's room
    /// again with the use grown since would count that growth twice before
    /// the card shows it, so only a new look moves the ceiling, and only
    /// down: the pool's own loads, once on the card, take from the room what
    /// they add to the use, and leave the sum where it was.
    fn pause_ceiling(&self, look: u64, room: u64) -> u64 {
        let ceiling = CEILING.load(Relaxed);
        if ceiling != 0 && CEILING_LOOK.load(Relaxed) == look {
            return ceiling;
        }
        let used = self.used();
        let fresh = loan_ceiling(used, OWN.load(Relaxed), Some(room));
        let ceiling = if ceiling == 0 {
            fresh
        } else {
            ceiling.min(fresh).max(used)
        };
        CEILING.store(ceiling, Relaxed);
        CEILING_LOOK.store(look, Relaxed);
        ceiling
    }

    /// The budget and the count of loans now, for [`Locked::unlend`].
    fn loans(&self) -> (u64, u64) {
        (self.budget(), LOANS.load(Relaxed))
    }

    /// A hand-out refused after loans made for it ([`Locked::lend`]) leaves
    /// nothing handed out: the budget goes back to what it was `before`
    /// them ([`Locked::loans`], taken under the same hold of the lock), and
    /// so does the count of loans. Never under the use: the title's count is
    /// back where it was then, and at most the budget then. The hand-out's
    /// last settle ([`alloc_map`]) then keeps it to the pause as it is by
    /// then.
    fn unlend(&self, before: (u64, u64)) {
        LOANS.store(before.1, Relaxed);
        if self.budget() != before.0 {
            self.set_budget(before.0.max(self.used().saturating_add(0xFFFF) & !0xFFFF));
        }
    }

    /// The budget the title sees, kept to its streaming pause; at every
    /// hand-out and release. In the pause, with a lowered budget and figures
    /// of the card, the budget stands at most at the pause's ceiling, never
    /// under the use ([`Locked::pause_ceiling`]): the card's room bounds all
    /// the pool's growth in the pause, not only what a loan lets past the
    /// lowered budget ([`Locked::lend`]), but also the hand-outs that fit
    /// under it and the title's own reservations from the pool, which it
    /// checks against the budget itself. With no figures the budget is left
    /// as it stands, as without the pause. Once the pause is over the budget
    /// goes back to the lowered one: at once where the pause held it under,
    /// with the use where it lent past ([`repaid`]). Said once a pause where
    /// the pause held the budget under the lowered one, and at the end of a
    /// pause where anything was said in it. The pause byte and the card's
    /// room are read once each, and what was found is given back ([`Pause`]):
    /// a loan is decided by it ([`Locked::lend`]), so by the ceiling the
    /// budget was held to.
    fn settle(&self) -> Pause {
        let lowered = LOWERED.load(Relaxed);
        if lowered == 0 {
            return Pause::Off;
        }
        let budget = self.budget();
        let mb = |b: u64| b >> 20;
        if !self.streaming_pause() {
            if self.menu_paused() {
                CEILING.store(0, Relaxed);
                let own = OWN.load(Relaxed);
                let used_up = self.used().saturating_add(0xFFFF) & !0xFFFF;
                let ceiling = (lowered.saturating_add(MENU_LOAN).min(own) & !0xFFFF).max(used_up);
                if budget > ceiling {
                    self.set_budget(repaid(budget, ceiling, self.used()));
                }
                return Pause::Menu { ceiling };
            }
            if CEILING.load(Relaxed) == 0 && budget == kept_total(lowered, OWN.load(Relaxed)) && PAUSE_SAID.load(Relaxed) == 0 {
                return Pause::Off;
            }
            CEILING.store(0, Relaxed);
            if PAUSE_SAID.swap(0, Relaxed) != 0 {
                tracing::info!(
                    loans = LOANS.load(Relaxed),
                    "streamed memory: the title's streaming pause is over with the budget at {} MB (in use {} MB); \
                     it goes back to {} MB{}",
                    mb(budget),
                    mb(self.used()),
                    mb(lowered),
                    if budget > lowered {
                        " as the use falls"
                    } else {
                        ""
                    }
                );
            }
            let to = if budget < lowered {
                lowered
            } else {
                repaid(budget, lowered, self.used())
            };
            if to != budget {
                self.set_budget(to);
                if budget > lowered && to == lowered {
                    tracing::info!(
                        "streamed memory: the budget lent is back at {} MB",
                        mb(lowered)
                    );
                }
            }
            return Pause::Off;
        }
        let (look, room) = crate::cardmem::room();
        // With no figures of the card the pause lends as if it had no
        // room: up to the title's own budget all the same (`loan_ceiling`).
        let room = room.unwrap_or(0);
        let ceiling = self.pause_ceiling(look, room);
        let used = self.used();
        // In 64 KiB, as every budget: the ceiling down to one, the use up.
        let held = (ceiling & !0xFFFF).max(used.saturating_add(0xFFFF) & !0xFFFF);
        if budget > held {
            self.set_budget(held);
            if held < lowered && PAUSE_SAID.fetch_or(SAID_HELD, Relaxed) & SAID_HELD == 0 {
                tracing::info!(
                    card_room_mb = mb(room),
                    "streamed memory: the title holds the game for the streaming around a point with {} MB of its \
                     pool in use: its budget stands at {} MB in this pause, under the {} MB asked for, so that the \
                     pool does not grow past the card's room",
                    mb(used),
                    mb(held),
                    mb(lowered)
                );
            }
        }
        Pause::Streaming { ceiling, room }
    }
}

/// The title's streaming or menu pause as a settle found it ([`Locked::settle`]):
/// what a loan is decided by.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pause {
    /// No budget lowered, or no streaming/menu pause held: nothing is lent.
    Off,
    /// The streaming pause held, with the pool's `ceiling` ([`Locked::pause_ceiling`])
    /// that the budget was held to, and the card's `room` at its look.
    Streaming { ceiling: u64, room: u64 },
    /// A pause menu or the map held while in the world, lending up to
    /// [`MENU_LOAN`] past the lowered budget (capped at the title's own).
    Menu { ceiling: u64 },
}

/// The budget a hand-out of `asked` bytes raises the pool's to while the
/// title holds its streaming pause, with `used` in use: enough for it and
/// [`LOAN_STEP`] more, never under `budget`, and never over `ceiling`, not
/// even where `budget` stands over it (review on #2203: it comes down to the
/// ceiling); `None` where the hand-out would not fit under `ceiling` (it is
/// refused). Multiples of 64 KiB, as the title counts its use: the ceiling
/// is taken down to one first, so a loan is never rounded under what it
/// lends for.
fn loan(used: u64, asked: u64, budget: u64, ceiling: u64) -> Option<u64> {
    let ceiling = ceiling & !0xFFFF;
    let need = used.checked_add(asked)?;
    (need <= ceiling).then(|| {
        (need.saturating_add(LOAN_STEP) & !0xFFFF)
            .max(budget)
            .min(ceiling)
    })
}

/// The most the pool may hold in a streaming pause, at a look at the card:
/// what it holds (`used`, the title's count of all its pages, of the CPU's
/// chunks and of the GPU's) and as much more as the card has `room` for
/// under its target, at most the title's `own` budget; never under `used`,
/// so no page held is taken from the pool. The room is the card's free
/// memory past everything on it, the GPU-backed part of the pool included,
/// so it is added to the use. Never to the budget: the part of the budget
/// over the use holds nothing, on the card or anywhere. A hand-out's kind
/// is not known when the budget is raised for the next ones, so all growth
/// is counted against the room, though the CPU's chunks take none of it.
/// With no figures from the system (`room` `None`) nothing past `used`.
///
/// The pause is never held under the title's `own` budget, however little
/// room the card shows: a hand-out refused in the pause is the title's own
/// deadlock check (`int3` at +0x2279daa), so players' 8 GB cards ended the
/// game in every loading pause the card looked full in. Past the card's
/// room the system pages the pool out (a stutter), which is far better.
fn loan_ceiling(used: u64, own: u64, room: Option<u64>) -> u64 {
    let _ = room;
    (own & !0xFFFF).max(used)
}

/// The budget once the streaming pause is over, with `used` in use: down
/// to the use (in 64 KiB) or to the `lowered` one, whichever is more, and
/// never up.
fn repaid(budget: u64, lowered: u64, used: u64) -> u64 {
    budget.min(lowered.max(used.saturating_add(0xFFFF) & !0xFFFF))
}

/// What a block was handed out for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A resource map's virtual chunk: the CPU's.
    Cpu,
    /// A physical chunk: the GPU's.
    Gpu,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed: its chunk's.
    committed: u32,
}

/// A small page: whether it holds GPU chunks, and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    gpu: bool,
    used: u16,
    /// Slots given back while a storage read still wrote them: free again
    /// once it does not ([`State::settle_slots`]).
    resting: u16,
}

impl Small {
    /// The slots a hand-out may not take.
    fn taken(self) -> u16 {
        self.used | self.resting
    }
}

/// The longest run of free slots in a small page's bitmap: its start and
/// length.
fn longest_free(used: u16) -> (u32, u32) {
    let (mut best, mut at, mut run) = ((0, 0), 0, 0);
    for slot in 0..16 {
        if used >> slot & 1 == 0 {
            if run == 0 {
                at = slot;
            }
            run += 1;
            if run > best.1 {
                best = (at, run);
            }
        } else {
            run = 0;
        }
    }
    best
}

/// The first run of `n` free slots in a small page's bitmap.
fn first_fit(used: u16, n: u32) -> Option<u32> {
    let mask = ((1u32 << n) - 1) as u16;
    (0..=16 - n).find(|&slot| used & (mask << slot) == 0)
}

/// The buddy allocator over the arena's pages: free blocks by order, each
/// at a page aligned to its size.
struct Buddy {
    free: Vec<BTreeSet<u32>>,
}

impl Buddy {
    fn new(pages: u32) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        while at < pages {
            let order = (0..=MAX_ORDER as u32)
                .rev()
                .find(|&k| at % (1 << k) == 0 && at as u64 + (1u64 << k) <= pages as u64)
                .unwrap_or(0);
            free[order as usize].insert(at);
            at += 1 << order;
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        let (mut k, at) = (order..=MAX_ORDER)
            .filter_map(|k| Some((k, *self.free[k].first()?)))
            .min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    fn give(&mut self, mut at: u32, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = at ^ (1 << order);
            if !self.free[order].remove(&buddy) {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        self.free[order].insert(at);
    }
}

/// The order of the block for `bytes`: the power of two of pages that holds
/// them.
fn order_for(bytes: u64) -> usize {
    let pages = bytes.div_ceil(PAGE as u64).max(1);
    pages.next_power_of_two().trailing_zeros() as usize
}

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

struct State {
    base: usize,
    pages: u32,
    buddy: Buddy,
    /// Live blocks by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1) and longest free
    /// run (1 to 16) the pages that have it.
    small: BTreeMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 2],
    /// Blocks given back while a storage read still wrote them (first
    /// page, order and committed pages): free again once it does not
    /// ([`State::settle`]).
    resting: Vec<(u32, usize, u32)>,
    /// The small pages with resting slots, each once.
    resting_small: Vec<u32>,
    /// What is handed out, by the allocator's own count: blocks of chunks
    /// (their chunks' bytes rounded to 64 KiB), small pages (64 KiB each).
    counted: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new(base: usize, pages: u32) -> State {
        State {
            base,
            pages,
            buddy: Buddy::new(pages),
            blocks: BTreeMap::new(),
            small: BTreeMap::new(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            resting: Vec::new(),
            resting_small: Vec::new(),
            counted: 0,
        }
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = (off / PAGE) as u32;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes `[at, at + len)`. Asks the
    /// scheduler's destination index with the allocator's lock held:
    /// counted, with its time.
    fn written(at: usize, len: usize) -> bool {
        let Some(f) = IN_FLIGHT.get() else {
            return false;
        };
        let started = std::time::Instant::now();
        let written = f(at, len);
        add(IN_FLIGHT_ASKS, 1);
        add(IN_FLIGHT_NS, started.elapsed().as_nanos() as u64);
        written
    }

    /// A block nothing holds any more, its first `committed` pages
    /// committed, goes back to the free ones and its pages to the system,
    /// unless a storage read still writes it: then it rests as it is.
    fn give(&mut self, page: u32, order: usize, committed: u32) {
        if Self::written(self.address(page), PAGE << order) {
            self.resting.push((page, order, committed));
            add(RESTED, 1);
        } else {
            self.decommit(page, committed);
            self.buddy.give(page, order);
        }
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        if self.resting.is_empty() {
            return;
        }
        let resting = std::mem::take(&mut self.resting);
        for (page, order, committed) in resting {
            if Self::written(self.address(page), PAGE << order) {
                self.resting.push((page, order, committed));
            } else {
                self.decommit(page, committed);
                self.buddy.give(page, order);
            }
        }
    }

    /// Those of `slots` (some) on `page` that a storage read still writes:
    /// asked for all at once first, as nearly always none is.
    fn written_slots(&self, page: u32, slots: u16) -> u16 {
        let at = |slot: u32| self.address(page) + slot as usize * SLOT;
        let (first, end) = (slots.trailing_zeros(), 16 - slots.leading_zeros());
        if !Self::written(at(first), (end - first) as usize * SLOT) {
            return 0;
        }
        (first..end)
            .filter(|&slot| slots >> slot & 1 != 0 && Self::written(at(slot), SLOT))
            .fold(0, |written, slot| written | 1 << slot)
    }

    /// The resting slots whose reads are done go back to the free ones.
    fn settle_slots(&mut self) {
        for page in std::mem::take(&mut self.resting_small) {
            let mut s = self.small[&page];
            s.resting = self.written_slots(page, s.resting);
            self.set_small(page, s);
            if s.resting != 0 {
                self.resting_small.push(page);
            }
        }
    }

    /// The lowest small page of the class with `n` free slots in a row.
    fn page_with(&self, n: u32, gpu: bool) -> Option<u32> {
        (n as usize..=16)
            .filter_map(|run| self.runs[usize::from(gpu)][run].first().copied())
            .min()
    }

    /// Commits `pages` pages from `page`, which a hand-out takes from the
    /// free ones (none of them committed); false if the host refused.
    fn commit(&self, page: u32, pages: u32) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
        let _zone = jaxe_tracy::zone_fine!("streamed: arena pages committed");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: inside the arena's reservation, which is ours.
        let done = unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        // Preserve the OS error before timing or tracing can call Windows again.
        let failure = done.is_null().then(std::io::Error::last_os_error);
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if let Some(error) = failure {
            let commit = system_commit_bytes();
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                win32_error = error.raw_os_error(),
                error = %error,
                arena_committed_bytes = COMMITTED.load(Relaxed),
                system_committed_bytes = commit.map(|(used, _)| used),
                system_commit_limit_bytes = commit.map(|(_, limit)| limit),
                "streamed memory: the host refused to commit pages of the arena; the hand-out is refused"
            );
            return false;
        }
        add(COMMITS, 1);
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// The `pages` committed pages from `page`, of a block that goes back
    /// to the free ones, go back to the system. Refused (said): they stay
    /// committed and counted, a later hand-out's commit finds them so, and
    /// the count of committed bytes runs high by them from then on.
    fn decommit(&self, page: u32, pages: u32) {
        use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
        let _zone = jaxe_tracy::zone_fine!("streamed: arena pages decommitted");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: pages of the arena's reservation that nothing is handed
        // out in and no storage read writes (`give`, `settle`).
        let done = unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) } != 0;
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to decommit pages of the arena; they stay committed"
            );
            return;
        }
        add(DECOMMITS, 1);
        COMMITTED.fetch_sub(len as u64, Relaxed);
    }

    /// A block that holds `bytes`, handed out as `kind`: it counts `bytes`
    /// (a multiple of 64 KiB).
    fn block(&mut self, bytes: u64, kind: Kind) -> Option<usize> {
        let order = order_for(bytes);
        self.settle();
        let Some(page) = self.buddy.take(order) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        if !self.commit(page, committed) {
            self.buddy.give(page, order);
            add(REFUSED_ROOM, 1);
            return None;
        }
        self.blocks.insert(
            page,
            Block {
                order: order as u8,
                kind,
                committed,
            },
        );
        self.counted += round64k(bytes);
        Some(self.address(page))
    }

    /// Gives back the block at `address` that was handed out as `kind` for
    /// `bytes`: its bytes counted, or None (said) if no such block is live.
    fn unblock(&mut self, address: usize, bytes: u64, kind: Kind, what: &str) -> Option<Block> {
        let page = self
            .page_of(address)
            .filter(|&p| self.address(p) == address);
        let Some((page, b)) = page.and_then(|p| Some((p, *self.blocks.get(&p)?))) else {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"
            ));
            return None;
        };
        if b.kind != kind || (PAGE << b.order) < round64k(bytes) as usize {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {:#x} bytes); \
                 nothing is given back",
                b.kind,
                PAGE << b.order
            ));
            return None;
        }
        self.blocks.remove(&page);
        self.give(page, b.order as usize, b.committed);
        self.counted = self.counted.saturating_sub(round64k(bytes));
        // The buffers whose memory lies in it have their pieces released, and the
        // ray-tracing structures named in it end.
        crate::pieces::released(address, PAGE << b.order);
        crate::rt::released(address, PAGE << b.order);
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        let run = if s.taken() == u16::MAX {
            0
        } else {
            longest_free(s.taken()).1
        } as usize;
        if run == 0 {
            return;
        }
        let set = &mut self.runs[usize::from(s.gpu)][run];
        if on {
            set.insert(page);
        } else {
            set.remove(&page);
        }
    }

    fn set_small(&mut self, page: u32, s: Small) {
        if let Some(old) = self.small.insert(page, s) {
            self.index(page, old, false);
        }
        self.index(page, s, true);
    }

    /// `n` slots (1 to 16) in a small page of the class, from an existing
    /// page if one has them; a new page adds 64 KiB to the title's count,
    /// unless it stands at the budget.
    fn slots(&mut self, t: &Locked, n: u32, gpu: bool) -> Option<usize> {
        if n <= 15 {
            let mut found = self.page_with(n, gpu);
            if found.is_none() && !self.resting_small.is_empty() {
                self.settle_slots();
                found = self.page_with(n, gpu);
            }
            if let Some(page) = found {
                let mut s = self.small[&page];
                let slot =
                    first_fit(s.taken(), n).expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Some(self.address(page) + slot as usize * SLOT);
            }
        }
        // At or past it: a budget stepping back from a loan stands at the
        // use, never under it ([`repaid`]), but no small page may take the
        // use past it.
        if t.budget().saturating_sub(t.used()) < PAGE as u64 && !t.lend(PAGE as u64) {
            t.starve();
            add(REFUSED_BUDGET, 1);
            return None;
        }
        self.settle();
        let Some(page) = self.buddy.take(0) else {
            add(REFUSED_ROOM, 1);
            return None;
        };
        if !self.commit(page, 1) {
            self.buddy.give(page, 0);
            add(REFUSED_ROOM, 1);
            return None;
        }
        t.set_used(t.used() + PAGE as u64);
        self.counted += PAGE as u64;
        self.set_small(
            page,
            Small {
                gpu,
                used: ((1u32 << n) - 1) as u16,
                resting: 0,
            },
        );
        add(SMALL_PAGES, 1);
        Some(self.address(page))
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and takes 64 KiB from the title's count.
    fn unslot(&mut self, t: &Locked, address: usize, n: u32, what: &str) {
        let Some(page) = self.page_of(address) else {
            breach(format_args!(
                "{what}: {address:#x} is outside the arena; nothing is given back"
            ));
            return;
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        if n == 0 || slot + n > 16 || address % SLOT != 0 {
            breach(format_args!(
                "{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return;
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 => {
                    let gpu = b.kind == Kind::Gpu;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(
                        page,
                        Small {
                            gpu,
                            used: u16::MAX,
                            resting: 0,
                        },
                    );
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return;
                }
            }
        }
        let mut s = self.small[&page];
        let mask = (((1u32 << n) - 1) as u16) << slot;
        if s.used & mask != mask {
            breach(format_args!(
                "{what}: {n} slots from {address:#x}, of which some were not handed out (page {:#06x}); nothing is \
                 given back",
                s.used
            ));
            return;
        }
        s.used &= !mask;
        // The buffers whose memory lies in the slots have their pieces
        // released, and the ray-tracing structures named in them end.
        crate::pieces::released(address, (n as usize) << 12);
        crate::rt::released(address, (n as usize) << 12);
        if s.used != 0 {
            let written = self.written_slots(page, mask);
            if written != 0 {
                if s.resting == 0 {
                    self.resting_small.push(page);
                }
                s.resting |= written;
                add(RESTED, 1);
            }
            self.set_small(page, s);
            return;
        }
        // The whole page is asked about below, with the slots that rest.
        self.resting_small.retain(|&p| p != page);
        self.index(page, self.small[&page], false);
        self.small.remove(&page);
        self.give(page, 0, 1);
        t.set_used(t.used().wrapping_sub(PAGE as u64));
        self.counted = self.counted.saturating_sub(PAGE as u64);
        add(SMALL_EMPTIED, 1);
        // The title's pager unmaps it for both processors.
        let at = self.address(page);
        crate::texevents::unmapped(at, PAGE);
    }
}

/// A chunk of a resource map, 24 bytes from +16: `{source, destination,
/// size}`; the virtual chunks first.
///
/// # Safety
/// `map` is a live resource map with at least `i + 1` chunks.
unsafe fn chunk(map: *mut u8, i: usize) -> *mut u64 {
    // SAFETY: by the contract.
    unsafe { map.add(16 + 24 * i).cast::<u64>() }
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map,
/// the map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
pub unsafe fn alloc_map(map: *mut u8) -> bool {
    let t = Locked::take();
    // SAFETY: by the contract.
    let done = unsafe { alloc_map_locked(&t, map) };
    // However the hand-out ended, the title gets its lock back with the
    // budget settled by the pause and the card's room as they are now: a
    // look or a change of the pause that came while it ran, or loans taken
    // back, are not left to the next hand-out or release (review on #2203).
    t.settle();
    done
}

/// [`alloc_map`] under the title's lock, `t`.
///
/// # Safety
/// As [`alloc_map`].
unsafe fn alloc_map_locked(t: &Locked, map: *mut u8) -> bool {
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    // VODKA 7bb21547 / Larp #2411. Reserve whole blocks now. A small
    // chunk may fit a page we already paid for, even at the pool limit.
    let mut blocks = 0u64;
    for i in 0..count {
        let bytes = size(i);
        if bytes >= BIG {
            let Some(sum) = bytes.checked_next_multiple_of(PAGE as u64)
                .and_then(|n| blocks.checked_add(n)) else {
                t.starve();
                add(REFUSED_BUDGET, 1);
                return false;
            };
            blocks = sum;
        }
    }
    t.settle();
    // As the budget stands before any loan of this map's (for the map, or
    // for a new small page of it): a map refused after them takes them back.
    let before = t.loans();
    let used = t.used();
    if blocks != 0 && used.checked_add(blocks).is_none_or(|n| n > t.budget()) && !t.lend(blocks) {
        t.unlend(before);
        t.starve();
        add(REFUSED_BUDGET, 1);
        return false;
    }
    let mut g = state();
    let Some(st) = g.as_mut() else {
        t.unlend(before);
        breach(format_args!(
            "a resource map's hand-out before the arena was opened; it is refused"
        ));
        return false;
    };
    t.set_used(used + blocks);
    let mut done = 0;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let at = if s < BIG {
            st.slots(t, slots_for(s), gpu)
        } else {
            st.block(round64k(s), if gpu { Kind::Gpu } else { Kind::Cpu })
        };
        let Some(at) = at else { break };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if done < count {
        // What was handed out goes back, the last first; the title's count
        // keeps only what its small pages did.
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                st.unslot(t, at, slots_for(s), "a refused map's hand-out back");
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        t.set_used(used);
        // Nothing of the map stays handed out (the title's count is back
        // where it was), and nothing it was lent stays lent, in the pause or
        // out of it (`settle` keeps a loan through the pause).
        t.unlend(before);
        add(REFUSED_MAPS, 1);
        return false;
    }
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        if s >= BIG {
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    t.peak();
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe {
        map.add(8)
            .cast::<u64>()
            .write_unaligned(map.add(24).cast::<u64>().read_unaligned())
    };
    true
}

/// The slots of a small chunk of `size` bytes; a chunk of no bytes takes
/// one, so that its address is its own.
fn slots_for(size: u64) -> u32 {
    (size.wrapping_add(4095) >> 12).clamp(1, 16) as u32
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the map's chunks
/// go back, but with a page count at +2 (`small_pages`) the last virtual
/// chunk keeps its first `small_pages` slots (as a small page), and the
/// title's loop then walks one chunk fewer from the first.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(map: *mut u8) {
    let t = Locked::take();
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) = unsafe {
        (
            usize::from(map.read()),
            usize::from(map.add(1).read()),
            map.add(2).cast::<u16>().read_unaligned(),
        )
    };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!(
            "a resource map's release before the arena was opened; nothing is given back"
        ));
        return;
    };
    // The first physical chunk, as the header says.
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        trim(st, &t, at, size, kept);
        virtuals -= 1;
    } else if kept != 0 {
        breach(format_args!(
            "a map with a page count and no virtual chunk; the count is not read"
        ));
    }
    if kept != 0 && physicals != 0 {
        breach(format_args!(
            "a map with a page count and {physicals} physical chunks: the title's release walks its chunks from the \
             first to one before the last, as here"
        ));
    }
    for i in 0..virtuals + physicals {
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let gpu = i >= first_physical;
        if size < BIG {
            st.unslot(&t, at, slots_for(size), "a map's small chunk");
            add(
                if gpu {
                    FREED_SLOTS_GPU
                } else {
                    FREED_SLOTS_CPU
                },
                1,
            );
            continue;
        }
        let bytes = round64k(size);
        if st
            .unblock(
                at,
                bytes,
                if gpu { Kind::Gpu } else { Kind::Cpu },
                "a map's chunk",
            )
            .is_none()
        {
            continue;
        }
        t.set_used(t.used().wrapping_sub(bytes));
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
        if gpu {
            crate::texevents::unmapped(at, bytes as usize);
        }
    }
    t.settle();
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
fn trim(st: &mut State, t: &Locked, at: usize, size: u64, kept: u16) {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!(
                "a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"
            ));
            return;
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!(
                "a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"
            ));
            return;
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return;
        }
        if kept & 0xF != 0 {
            st.unslot(
                t,
                at + (usize::from(kept) << 12),
                16 - u32::from(kept & 0xF),
                "a trim",
            );
        }
        return;
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of
    // pages that is not there (its 64 KiB rounding of the size is 0 and of
    // the kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        st.unslot(
            t,
            at + (usize::from(kept) << 12),
            n - u32::from(kept),
            "a trim of a small chunk",
        );
    }
}

/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the report.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!(
            "streamed memory: {what} (an invariant of the allocator broken; {} so far)",
            n + 1
        );
    } else if n == SAID {
        tracing::error!(
            "streamed memory: further broken invariants are counted in the report only"
        );
    }
}

// Per-frame counts.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 5;
const FREED_GPU: usize = 6;
const FREED_SLOTS_CPU: usize = 7;
const FREED_SLOTS_GPU: usize = 8;
const SMALL_PAGES: usize = 10;
const SMALL_EMPTIED: usize = 11;
const MADE_SMALL: usize = 12;
const TRIMS: usize = 13;
const REFUSED_BUDGET: usize = 14;
const REFUSED_MAPS: usize = 15;
const REFUSED_ROOM: usize = 16;
const RESTED: usize = 21;
const COMMITS: usize = 22;
const DECOMMITS: usize = 23;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 24;
/// Asks whether a storage read writes a range ([`State::written`]), and
/// the nanoseconds in them.
const IN_FLIGHT_ASKS: usize = 25;
const IN_FLIGHT_NS: usize = 26;
const COUNTS: usize = 27;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Snapshot only after a refused commit. The totals cover all processes.
#[cold]
fn system_commit_bytes() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut info = PERFORMANCE_INFORMATION { cb: size, ..Default::default() };
    // SAFETY: the length matches the writable structure passed to Windows.
    if unsafe { GetPerformanceInfo(&mut info, size) } == 0 {
        return None;
    }
    Some((
        info.CommitTotal.checked_mul(info.PageSize)? as u64,
        info.CommitLimit.checked_mul(info.PageSize)? as u64,
    ))
}

#[test]
fn refused_commit_diagnostics_read_system_bytes() {
    let (used, limit) = system_commit_bytes().expect("Windows system commit counters");
    assert!(used > 0 && limit > 0);
    assert_eq!(used % 4096, 0);
    assert_eq!(limit % 4096, 0);
}

/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);

// Independent of the variable interval of the diagnostic frame log.
static ROOM_REFUSALS: AtomicU64 = AtomicU64::new(0);
static BUDGET_REFUSALS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn take_refusals() -> (u64, u64, bool) {
    (
        ROOM_REFUSALS.swap(0, Relaxed),
        BUDGET_REFUSALS.swap(0, Relaxed),
        auto::GROWING.load(Relaxed),
    )
}

fn add(i: usize, n: u64) {
    if i == REFUSED_ROOM {
        ROOM_REFUSALS.fetch_add(n, Relaxed);
    } else if i == REFUSED_BUDGET {
        BUDGET_REFUSALS.fetch_add(n, Relaxed);
    }
    FRAME[i].fetch_add(n, Relaxed);
}

/// The allocator's frame line, in every build, beside the line of changes
/// of title memory's mapping (`crate::host`).
pub(crate) fn line(frames: f64) {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let c: [f64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed) as f64 / frames);
    // The registry walk and allocator lock below are only for the debug
    // line. Do not stop a title present or streaming worker for a hidden line.
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let (counted, resting) = state().as_ref().map_or((0, 0), |s| {
        (s.counted, s.resting.len() + s.resting_small.len())
    });
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock, for the log.
    let (used, budget) = unsafe {
        (
            (t.used as *const u64).read_volatile(),
            (t.budget as *const u64).read_volatile(),
        )
    };
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let (textures, texture_bytes, texture_pages) =
        crate::texevents::placed_in(ARENA[0].load(Relaxed) as u64, ARENA[1].load(Relaxed) as u64);
    tracing::debug!(
        "streamed memory per frame (the layer's allocator): handed out {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU \
         slot runs, {:.1} GPU slot runs ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU blocks, \
         {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made small \
         pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; given back \
         under a read {:.2} (resting now {}); now in use {:.1} MB by its count, {:.1} MB by the title's \
         (g_mem_stream_pool_used, budget {:.1} MB), arena committed {:.1} MB ({:.1} commits and {:.1} decommits a \
         frame, {:.3} ms in them); {:.1} asks whether a storage read writes memory given back, {:.3} ms in them; \
         textures placed in it now {} of \
         {:.1} MB, {:.1} MB of that on pages that hold nothing else; loaded textures' pages given up to the system \
         since the start {:.1} MB; broken invariants since the start {}",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        resting,
        mb(counted),
        mb(used),
        mb(budget),
        mb(COMMITTED.load(Relaxed)),
        c[COMMITS],
        c[DECOMMITS],
        c[SYSTEM_NS] / 1e6,
        c[IN_FLIGHT_ASKS],
        c[IN_FLIGHT_NS] / 1e6,
        textures,
        mb(texture_bytes),
        mb(texture_pages),
        mb(crate::mips::given_up_bytes()),
        BREACHES.load(Relaxed),
    );
}

/// Whether the budget is lent while the title waits on its streaming pause
/// (`JAXE_STREAM_LOAN`, on unless `0` or `off`): the title's own deadlock
/// check (`int3` at +0x2279daa) ends the game when the lowered budget of an
/// 8 GB card leaves the pool full of what it may not give back while the
/// game is held for streaming.
fn stream_loan_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let off = std::env::var("JAXE_STREAM_LOAN").ok().is_some_and(|v| {
            let v = v.trim();
            v == "0" || v.eq_ignore_ascii_case("off")
        });
        !off
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const MIB: u64 = 1 << 20;

    #[test]
    fn pressure_floor_requires_consecutive_samples_and_recovers_in_steps() {
        let mut pressure = auto::Pressure::default();
        let mut tick = |now, used, paused| {
            pressure.adjust(now * MIB, 3600 * MIB, 3000 * MIB, used * MIB, 9600 * MIB, paused) / MIB
        };
        assert_eq!(tick(3600u64, 9700u64, false), 3600);
        assert_eq!(tick(3600, 9700, true), 3600);
        assert_eq!(tick(3600, 9700, false), 3600);
        assert_eq!(tick(3600, 9600, false), 3600);
        assert_eq!(tick(3600, 9700, false), 3600);
        assert_eq!(tick(3600, 9700, false), 3344);
        assert_eq!(tick(3344, 9700, false), 3088);
        assert_eq!(tick(3088, 9700, false), 3000);
        assert_eq!(tick(3000, 9700, false), 3000);
        assert_eq!(tick(3000, 9000, false), 3000);
        assert_eq!(tick(3000, 8000, true), 3000);
        assert_eq!(tick(3000, 8000, false), 3256);
        assert_eq!(tick(3512, 8000, false), 3600);
    }

    /// In the pause a hand-out is lent up to the title's own budget even with
    /// no room on the card: a refusal there is the title's deadlock `int3`.
    #[test]
    fn auto_pool_grows_with_room_and_falls_by_the_overshoot() {
        let own = 6236 * MIB;
        let target = 14000 * MIB;
        // Room: one step up when >= 2 GiB headroom, never past the title's own.
        let floor = 3600 * MIB;
        // Pool full, card with >= 2 GiB room: one step up, never past the title's own.
        assert_eq!(
            super::auto::next(3600 * MIB, own, floor, 3500 * MIB, 11500 * MIB, target),
            3856 * MIB
        );
        assert_eq!(
            super::auto::next(6200 * MIB, own, floor, 6200 * MIB, 11500 * MIB, target),
            own
        );
        // Room on the card but the pool not full: stays (a bigger pool costs frame rate).
        assert_eq!(
            super::auto::next(3600 * MIB, own, floor, 2000 * MIB, 10000 * MIB, target),
            3600 * MIB
        );
        // Under 2 GiB headroom: stays (e.g. 1.5 GiB left).
        assert_eq!(
            super::auto::next(4000 * MIB, own, floor, 4000 * MIB, 12500 * MIB, target),
            4000 * MIB
        );
        // Over: down by the overshoot and a step, never under the floor.
        assert_eq!(
            super::auto::next(5000 * MIB, own, floor, 5000 * MIB, 14500 * MIB, target),
            4244 * MIB
        );
        assert_eq!(
            super::auto::next(3700 * MIB, own, floor, 3700 * MIB, 16000 * MIB, target),
            floor
        );
    }

    #[test]
    fn six_gib_starting_pool_is_bounded_without_a_worker() {
        let physical = 6_u64 << 30;
        assert!(!use_pool_worker(true, physical));
        assert_eq!(small_card_cap(physical, 5226 * MIB), 1742 * MIB);
        assert_eq!(small_card_cap(physical, 3 << 30), 1536 * MIB);
        assert_eq!(small_card_cap(physical, 0), 2048 * MIB);
        assert_eq!(small_card_cap(physical, 8 << 30), 2048 * MIB);
    }

    #[test]
    fn small_cards_cap_and_small_categories_keep_their_budget() {
        assert_eq!(small_card_cap(16 << 30, 15 << 30), u64::MAX);
        assert_eq!(small_card_cap(0, 8 << 30), u64::MAX);
        assert_eq!(
            small_card_cap(8 << 30, 7 << 30),
            ((7u64 << 30) / 3) & !0xFFFF
        );
        assert_eq!(small_card_cap(8 << 30, 0), ((8u64 << 30) / 3) & !0xFFFF);
        assert_eq!(small_card_cap(8 << 30, 3 << 30), 1536 * MIB);
        assert!(!use_pool_worker(true, 8 << 30));
        assert!(use_pool_worker(true, 10 << 30));
        assert!(use_pool_worker(true, 16 << 30));
        assert!(use_pool_worker(true, 0));
        assert!(!use_pool_worker(false, 16 << 30));
        assert_eq!(scaled(16 * MIB, 2000 * MIB, 6236 * MIB), 16 * MIB);
        assert_eq!(scaled(64 * MIB, 2366 * MIB, 6236 * MIB), 64 * MIB);
        assert_eq!(scaled(80 * MIB, 3118 * MIB, 6236 * MIB), 40 * MIB);
        assert_eq!(scaled(1000 * MIB, 3118 * MIB, 6236 * MIB), 500 * MIB);
        assert_eq!(
            auto_ceiling(6236 * MIB, 3600 * MIB, 12 << 30),
            ((12u64 << 30) / 3) & !0xFFFF
        );
        assert_eq!(
            auto_ceiling(6236 * MIB, 2000 * MIB, 12 << 30),
            ((12u64 << 30) / 3) & !0xFFFF
        );
        assert_eq!(auto_ceiling(3977 * MIB, 2000 * MIB, 12 << 30), 3977 * MIB);
        assert_eq!(auto_ceiling(6236 * MIB, 3600 * MIB, 16 << 30), 6236 * MIB);
    }

    #[test]
    fn the_pause_lends_up_to_the_titles_own_budget_whatever_the_room() {
        assert_eq!(loan_ceiling(1500 * MIB, 3977 * MIB, Some(0)), 3977 * MIB);
        assert_eq!(loan_ceiling(1500 * MIB, 3977 * MIB, None), 3977 * MIB);
        assert_eq!(loan_ceiling(4000 * MIB, 3977 * MIB, Some(0)), 4000 * MIB);
    }

    #[test]
    fn a_loan_fits_the_hand_out_and_a_step_up_to_the_ceiling() {
        // The pool full at a budget of 2000 MB (#1523): a hand-out of 4 MB
        // raises it by what it needs and the step.
        assert_eq!(
            loan(2000 * MIB, 4 * MIB, 2000 * MIB, 3977 * MIB),
            Some(2068 * MIB)
        );
        // Near the ceiling: up to it and no further.
        assert_eq!(
            loan(3950 * MIB, 4 * MIB, 3950 * MIB, 3977 * MIB),
            Some(3977 * MIB)
        );
        // Past it: refused, as with no loan.
        assert_eq!(loan(3975 * MIB, 4 * MIB, 3975 * MIB, 3977 * MIB), None);
        // Never under the budget.
        assert_eq!(
            loan(2000 * MIB, 4 * MIB, 3000 * MIB, 3977 * MIB),
            Some(3000 * MIB)
        );
        // A garbage estimate that overflows is refused.
        assert_eq!(loan(u64::MAX, 1, 0, u64::MAX), None);
        // Review on 487fafd (#2203): a budget over the ceiling (a new look
        // lowered it), with a hand-out that fits under the ceiling: the
        // ceiling, never the budget over it.
        assert_eq!(
            loan(2000 * MIB, 64 * MIB, 2164 * MIB, 2100 * MIB),
            Some(2100 * MIB)
        );
        // And past the ceiling, refused.
        assert_eq!(loan(2000 * MIB, 200 * MIB, 2164 * MIB, 2100 * MIB), None);
        // A use and a ceiling off the title's 64 KiB: the ceiling is taken
        // down to 64 KiB first, so a hand-out between the two is refused,
        // never lent a budget rounded under it.
        let k64 = 64 << 10;
        assert_eq!(
            loan(
                2000 * MIB + k64 / 2,
                k64,
                2000 * MIB,
                2000 * MIB + 7 * k64 / 4
            ),
            None
        );
        assert_eq!(
            loan(2000 * MIB, k64, 2000 * MIB, 2000 * MIB + k64 + 1),
            Some(2000 * MIB + k64)
        );
    }

    #[test]
    fn a_budget_lent_steps_back_with_the_use_and_never_under_it() {
        assert_eq!(repaid(3000 * MIB, 2000 * MIB, 2500 * MIB), 2500 * MIB);
        // The use in 64 KiB, as the title counts it.
        assert_eq!(
            repaid(3000 * MIB, 2000 * MIB, 2500 * MIB + 1),
            2500 * MIB + 0x10000
        );
        assert_eq!(repaid(3000 * MIB, 2000 * MIB, 1800 * MIB), 2000 * MIB);
        // Never up.
        assert_eq!(repaid(2500 * MIB, 2000 * MIB, 2600 * MIB), 2500 * MIB);
        assert_eq!(repaid(2000 * MIB, 2000 * MIB, 2600 * MIB), 2000 * MIB);
    }

    // A title of statics for the tests that take its lock: its counters,
    // budgets and pause byte, and lock functions that do nothing. Those
    // tests run one at a time ([`title_of_statics`]) and set what they read.
    static T_USED: AtomicU64 = AtomicU64::new(0);
    static T_BUDGET: AtomicU64 = AtomicU64::new(0);
    static T_STARVED: AtomicU8 = AtomicU8::new(0);
    static T_PEAK: AtomicU64 = AtomicU64::new(0);
    static T_CATEGORIES: [AtomicU64; CATEGORIES] = [const { AtomicU64::new(0) }; CATEGORIES];
    static T_PAUSE: AtomicU8 = AtomicU8::new(0);
    static SERIAL: Mutex<()> = Mutex::new(());

    thread_local! {
        /// What a test does as the next loan starts ([`Locked::lend`]), once:
        /// a look at the card or a change of the pause that comes between a
        /// hand-out's settle and its loan.
        static AT_LEND: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    /// As a loan starts: what a test set for it ([`AT_LEND`]).
    pub(super) fn at_lend() {
        if let Some(f) = AT_LEND.with(|a| a.borrow_mut().take()) {
            f();
        }
    }

    /// Takes back what no loan ran; whether there was any.
    fn unarm_lend() -> bool {
        AT_LEND.with(|a| a.borrow_mut().take()).is_some()
    }

    /// Installs the title of statics (once), holds the tests that use it
    /// one at a time, and sets its pool at `used` of a budget lowered to
    /// `lowered` from 3977 MB, out of any pause, with nothing lent, and a
    /// look at the card that gives 4 GiB of room.
    fn title_of_statics(used: u64, lowered: u64) -> std::sync::MutexGuard<'static, ()> {
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        extern "system" fn nothing(_: usize) {}
        let _ = TITLE.set(Title {
            lock: 0,
            lock_fn: nothing as *const () as usize,
            unlock_fn: nothing as *const () as usize,
            used: T_USED.as_ptr() as usize,
            budget: T_BUDGET.as_ptr() as usize,
            starved: T_STARVED.as_ptr() as usize,
            peak: T_PEAK.as_ptr() as usize,
            categories: T_CATEGORIES.as_ptr() as usize,
            pause: T_PAUSE.as_ptr() as usize,
        });
        T_USED.store(used, Relaxed);
        T_BUDGET.store(lowered, Relaxed);
        T_STARVED.store(0, Relaxed);
        T_PAUSE.store(0, Relaxed);
        OWN.store(3977 * MIB, Relaxed);
        LOWERED.store(lowered, Relaxed);
        CEILING.store(0, Relaxed);
        LOANS.store(0, Relaxed);
        PAUSE_SAID.store(0, Relaxed);
        TEST_MENU_PAUSED.store(1, Relaxed);
        unarm_lend();
        crate::cardmem::set_room(Some(4096 * MIB));
        serial
    }

    #[test]
    #[ignore = "isolated non-Intel D3D12 host with 6 GiB or more available and no stream overrides"]
    fn intel_shared_pool_scales_world_keeps_ui_and_respects_manual_budget() {
        let own = 3977 * MIB;
        let _serial = title_of_statics(1024 * MIB, own);
        T_CATEGORIES[0].store(1029 * MIB, Relaxed);
        T_CATEGORIES[5].store(16 * MIB, Relaxed);
        crate::host::intel::simulate(0x64a0, true, true, true);
        crate::cardmem::auto::init(128 * MIB, false);
        crate::cardmem::ask(Some(6144 * MIB));
        assert!(!crate::cardmem::auto::enabled());
        ASKED.store(1400 * MIB, Relaxed);
        assert!(!auto::on());
        ASKED.store(0, Relaxed);
        assert!(auto::on());
        assert_eq!(crate::cardmem::figures().unwrap().budget, 6144 * MIB);
        lower_budget();
        let start = auto::floor(own).min(2048 * MIB);
        assert_eq!(LOWERED.load(Relaxed), start);
        assert_eq!(T_BUDGET.load(Relaxed), own);
        assert_eq!(T_CATEGORIES[0].load(Relaxed), scaled(1029 * MIB, start, own));
        assert_eq!(T_CATEGORIES[5].load(Relaxed), 16 * MIB);
    }

    #[test]
    #[ignore = "isolated D3D12 host with JAXE_TEST_VRAM_GB=6 and no explicit pool overrides"]
    fn legacy_streaming_recovers_then_releases_world_detail_without_starving_ui() {
        let own = 3977 * MIB;
        let _serial = title_of_statics(1800 * MIB, own);
        T_CATEGORIES[0].store(1029 * MIB, Relaxed);
        T_CATEGORIES[5].store(16 * MIB, Relaxed);
        crate::host::host().unwrap();
        crate::legacy_gpu::simulate_small_card();
        lower_budget();
        let start = LOWERED.load(Relaxed);
        assert!(start <= 1800 * MIB && start >= 1536 * MIB);
        assert!(keep_total());
        assert_eq!(T_BUDGET.load(Relaxed), own);
        for _ in 0..5 { adjust_small_pool(Some(1024 * MIB), 0, 0); }
        assert_eq!(LOWERED.load(Relaxed), start + SmallPool::STEP);
        for _ in 0..2 { adjust_small_pool(Some(0), 0, 0); }
        assert_eq!(LOWERED.load(Relaxed), start);
        Locked::take().settle();
        assert_eq!(T_CATEGORIES[0].load(Relaxed), scaled(1029 * MIB, start, own));
        assert_eq!(T_CATEGORIES[5].load(Relaxed), 16 * MIB);
        assert_eq!(T_BUDGET.load(Relaxed), own);
    }

    // Use the real adapter init and a disposable title. The floor fixes the
    // starting size irrespective of how much VRAM other processes are using.
    #[test]
    #[ignore = "isolated D3D12 host, 6/8 GB profile, JAXE_STREAM_KEEP_TOTAL=1, JAXE_STREAM_FLOOR_MB=1536"]
    fn adaptive_launch_grows_world_categories_and_preserves_ui_and_native_total() {
        let own = 3977 * MIB;
        let floor = 1536 * MIB;
        let _serial = title_of_statics(floor, own);
        T_CATEGORIES[0].store(1029 * MIB, Relaxed);
        T_CATEGORIES[5].store(16 * MIB, Relaxed);
        assert!(keep_total());
        lower_budget();
        assert_eq!(LOWERED.load(Relaxed), floor);
        assert_eq!(T_BUDGET.load(Relaxed), own);
        let safe = Some(1024 * MIB);
        for _ in 0..6 {
            assert!(!adjust_small_pool(safe, 0, 1));
        }
        assert_eq!(LOWERED.load(Relaxed), floor);
        for _ in 0..5 {
            adjust_small_pool(safe, 0, 0);
        }
        assert!(crate::cardmem::auto::enabled());
        let to = floor + SmallPool::STEP;
        assert_eq!(LOWERED.load(Relaxed), to);
        Locked::take().settle();
        assert_eq!(T_BUDGET.load(Relaxed), own);
        assert_eq!(T_CATEGORIES[0].load(Relaxed), scaled(1029 * MIB, to, own));
        assert_eq!(T_CATEGORIES[5].load(Relaxed), 16 * MIB);
        // An explicit stream size takes precedence over automatic management.
        *SMALL_POOL.lock().unwrap() = None;
        ASKED.store(1700 * MIB, Relaxed);
        lower_budget();
        assert_eq!(LOWERED.load(Relaxed), 1700 * MIB);
        assert!(SMALL_POOL.lock().unwrap().is_none());
    }

    #[test]
    #[ignore = "isolated D3D12 host, 14+ GB, default settings"]
    fn roomy_auto_starts_at_native_detail_with_pressure_management_enabled() {
        let own = 6236 * MIB;
        let _serial = title_of_statics(2000 * MIB, own);
        T_CATEGORIES[0].store(1855 * MIB, Relaxed);
        lower_budget();
        assert!(crate::cardmem::auto::enabled() && auto::on());
        assert!(SMALL_POOL.lock().unwrap().is_none());
        assert_eq!(LOWERED.load(Relaxed), own);
        assert_eq!(T_BUDGET.load(Relaxed), own);
        assert_eq!(T_CATEGORIES[0].load(Relaxed), 1855 * MIB);
    }

    #[test]
    #[ignore = "isolated D3D12 host, JAXE_MEMORY_AUTO=0"]
    fn memory_off_leaves_original_pool_and_categories_unmanaged() {
        let own = 3977 * MIB;
        let _serial = title_of_statics(1536 * MIB, own);
        T_CATEGORIES[0].store(1029 * MIB, Relaxed);
        lower_budget();
        assert!(!crate::cardmem::auto::enabled());
        assert!(SMALL_POOL.lock().unwrap().is_none());
        assert_eq!(LOWERED.load(Relaxed), own);
        assert_eq!(T_BUDGET.load(Relaxed), own);
        assert_eq!(T_CATEGORIES[0].load(Relaxed), 1029 * MIB);
    }

    #[test]
    fn small_pool_scales_the_title_only_with_sustained_demand_and_recovers() {
        let floor = 1742 * MIB;
        let _serial = title_of_statics(floor, floor);
        let own = OWN.load(Relaxed);
        let mut pool = SmallPool::new(own, floor, 6 << 30);
        assert_eq!(pool.ceiling, 2048 * MIB);
        assert_eq!(SmallPool::new(own, 2000 * MIB, 8 << 30).ceiling, 2512 * MIB);
        assert_eq!(SmallPool::new(2200 * MIB, 2000 * MIB, 8 << 30).ceiling, 2200 * MIB);
        CATEGORY_OWN[0].store(1029 * MIB, Relaxed);
        CATEGORY_OWN[5].store(16 * MIB, Relaxed);
        auto::rescale(own, floor);
        let safe = Some(800 * MIB);
        let hot = Some(0);
        for _ in 0..6 {
            assert!(!pool.adjust(safe, 0, 0, 256 * MIB)); // FG reserve
            assert!(!pool.adjust_pending(safe, 0, 0, 0, 256 * MIB));
            assert!(!pool.adjust(safe, 1, 0, 0)); // arena exhausted
            assert!(!pool.adjust(hot, 0, 0, 0));
        }
        for _ in 0..4 {
            assert!(pool.adjust(safe, 0, 0, 0));
        }
        assert!(!pool.adjust(None, 0, 0, 0)); // menu or missing figures
        for _ in 0..4 {
            assert!(pool.adjust(safe, 0, 0, 0));
        }
        assert_eq!(LOWERED.load(Relaxed), floor);
        assert!(pool.adjust(safe, 0, 0, 0));
        let raised = floor + SmallPool::STEP;
        assert_eq!(T_CATEGORIES[0].load(Relaxed), scaled(1029 * MIB, raised, own));
        assert_eq!(T_CATEGORIES[5].load(Relaxed), 16 * MIB);
        Locked::take().settle();
        assert_eq!(T_BUDGET.load(Relaxed), raised);
        assert!(!pool.adjust(hot, 0, 0, 0));
        assert_eq!(LOWERED.load(Relaxed), raised);
        for _ in 0..3 {
            assert!(!pool.adjust_pending(safe, 0, 0, 0, 1024 * MIB));
        }
        // Confirmed pressure still needs two consecutive samples.
        assert!(!pool.adjust(hot, 0, 0, 0));
        assert_eq!(LOWERED.load(Relaxed), raised);
        assert!(!pool.adjust(hot, 0, 0, 0));
        assert_eq!(LOWERED.load(Relaxed), floor);
        for _ in 0..16 {
            assert!(!pool.adjust(safe, 0, 1, 0));
        }
        T_USED.store(100 * MIB, Relaxed);
        for _ in 0..8 {
            assert!(!pool.adjust(safe, 0, 0, 0));
        }
        for _ in 0..15 {
            assert!(pool.adjust(safe, 0, 1, 0));
        }
        assert_eq!(LOWERED.load(Relaxed), pool.ceiling);
        assert!(!pool.adjust(safe, 0, 1, 0));
    }

    #[test]
    fn menu_pause_lends_up_to_menu_loan_repays_and_yields_to_streaming_pause() {
        let _serial = title_of_statics(2000 * MIB, 2000 * MIB);
        let t = Locked::take();

        // While playing: refused.
        assert!(!t.lend(4 * MIB));
        assert_eq!(T_BUDGET.load(Relaxed), 2000 * MIB);

        // Menu/map open: lends up to lowered + 384 MiB (capped at OWN = 3977 MiB).
        TEST_MENU_PAUSED.store(2, Relaxed);
        assert!(t.lend(4 * MIB));
        assert_eq!(T_BUDGET.load(Relaxed), 2068 * MIB);
        T_USED.store(2384 * MIB, Relaxed);
        // Past lowered + MENU_LOAN: refused.
        assert!(!t.lend(4 * MIB));

        // Transitioning directly into STREAMING_PAUSE gets the full OWN ceiling.
        T_PAUSE.store(STREAMING_PAUSE, Relaxed);
        assert!(t.lend(4 * MIB));
        assert_eq!(CEILING.load(Relaxed), 3977 * MIB);
        assert_eq!(T_BUDGET.load(Relaxed), 2452 * MIB);
        T_USED.store(2400 * MIB, Relaxed);

        // Closing streaming pause while menu stays open steps down to menu ceiling (2400 -> 2400 since > 2384).
        T_PAUSE.store(0, Relaxed);
        t.settle();
        assert_eq!(T_BUDGET.load(Relaxed), 2400 * MIB);

        // Closing menu repays back down to lowered as use falls.
        TEST_MENU_PAUSED.store(1, Relaxed);
        T_USED.store(2100 * MIB, Relaxed);
        t.settle();
        assert_eq!(T_BUDGET.load(Relaxed), 2100 * MIB);
        T_USED.store(1900 * MIB, Relaxed);
        t.settle();
        assert_eq!(T_BUDGET.load(Relaxed), 2000 * MIB);
    }

    #[test]
    fn only_the_streaming_pause_lends_and_the_loan_is_repaid_after_it() {
        let _serial = title_of_statics(2000 * MIB, 2000 * MIB);
        let t = Locked::take();

        // While the game runs, the lowered budget refuses as before.
        assert!(!t.lend(4 * MIB));
        assert_eq!(T_BUDGET.load(Relaxed), 2000 * MIB);
        // Another kind of pause alone lends nothing.
        T_PAUSE.store(1, Relaxed);
        assert!(!t.lend(4 * MIB));
        // The streaming pause (alone or with the other) lends.
        T_PAUSE.store(STREAMING_PAUSE | 1, Relaxed);
        assert!(t.lend(4 * MIB));
        assert_eq!(T_BUDGET.load(Relaxed), 2068 * MIB);
        assert_eq!(CEILING.load(Relaxed), 3977 * MIB);
        T_USED.store(2004 * MIB, Relaxed);
        // In the pause nothing is repaid.
        t.settle();
        assert_eq!(T_BUDGET.load(Relaxed), 2068 * MIB);
        // Over: back to the use, then to the lowered budget as it falls.
        T_PAUSE.store(0, Relaxed);
        t.settle();
        assert_eq!(CEILING.load(Relaxed), 0);
        assert_eq!(T_BUDGET.load(Relaxed), 2004 * MIB);
        T_USED.store(1900 * MIB, Relaxed);
        t.settle();
        assert_eq!(T_BUDGET.load(Relaxed), 2000 * MIB);
        // With no budget lowered nothing is lent.
        LOWERED.store(0, Relaxed);
        T_PAUSE.store(STREAMING_PAUSE, Relaxed);
        T_USED.store(2000 * MIB, Relaxed);
        assert!(!t.lend(4 * MIB));
        assert_eq!(T_BUDGET.load(Relaxed), 2000 * MIB);
    }

    /// A resource map of `sizes`, all virtual chunks, as the title lays one
    /// out: the counts at +0 and +1, the chunks' `{source, destination,
    /// size}` from +16.
    fn map_of(sizes: &[u64]) -> Vec<u8> {
        map_of_kinds(sizes, &[])
    }

    /// A resource map of `virtuals` (the CPU's chunks) then `physicals`
    /// (the GPU's).
    fn map_of_kinds(virtuals: &[u64], physicals: &[u64]) -> Vec<u8> {
        let sizes: Vec<u64> = virtuals.iter().chain(physicals).copied().collect();
        let mut map = vec![0u8; 16 + 24 * sizes.len()];
        map[0] = virtuals.len() as u8;
        map[1] = physicals.len() as u8;
        for (i, size) in sizes.iter().enumerate() {
            map[16 + 24 * i + 16..16 + 24 * i + 24].copy_from_slice(&size.to_le_bytes());
        }
        map
    }

    #[test]
    fn phone_slots_reuse_full_pool_and_mixed_maps_rollback() {
        use windows_sys::Win32::System::Memory::{
            MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let _serial = title_of_statics(2000 * MIB - 2 * PAGE as u64, 2000 * MIB);
        T_PAUSE.store(0, Relaxed);
        // SAFETY: private reservation and title-shaped test maps, released below.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE, PAGE_READWRITE);
            assert!(!base.is_null());
            *state() = Some(State::new(base as usize, 4));
            let mut first = map_of_kinds(&[4096], &[4096]);
            let mut next = map_of_kinds(&[4096], &[4096]);
            assert!(alloc_map(first.as_mut_ptr()));
            assert_eq!(T_USED.load(Relaxed), 2000 * MIB);
            assert!(alloc_map(next.as_mut_ptr()));
            free_map(next.as_mut_ptr());
            free_map(first.as_mut_ptr());
            let mut mixed = map_of_kinds(&[4096, PAGE as u64], &[4096]);
            assert!(!alloc_map(mixed.as_mut_ptr()));
            assert_eq!(T_USED.load(Relaxed), 2000 * MIB - 2 * PAGE as u64);
            assert!(alloc_map(first.as_mut_ptr()));
            free_map(first.as_mut_ptr());
            *state() = None;
            VirtualFree(base, 0, MEM_RELEASE);
        }
    }

    /// In the streaming pause, a map whose estimate is lent for, of which a
    /// small chunk makes a new small page (the title's count up 64 KiB) and
    /// a later chunk finds no room in the arena, is refused with nothing
    /// handed out, and nothing lent either: the budget, the count and the
    /// loans are where they were before the map. Then the arena has room
    /// again for that later chunk alone, which is lent for and stays lent.
    #[test]
    fn a_map_refused_after_its_loan_gives_the_loan_back() {
        use windows_sys::Win32::System::Memory::{
            MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let _serial = title_of_statics(2000 * MIB, 2000 * MIB);
        T_PAUSE.store(STREAMING_PAUSE, Relaxed);
        // An arena of two pages: the small page takes the first, and a block
        // of two pages then finds no room.
        // SAFETY: a new reservation, the test's own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_RESERVE, PAGE_READWRITE) }
            as usize;
        assert_ne!(base, 0, "the test's arena was reserved");
        *state() = Some(State::new(base, 2));

        let mut map = map_of(&[4096, 2 * PAGE as u64]);
        // SAFETY: a map of the title's shape, the test's own for the call.
        assert!(!unsafe { alloc_map(map.as_mut_ptr()) });
        assert_eq!(
            T_USED.load(Relaxed),
            2000 * MIB,
            "the small page went back with the map"
        );
        assert_eq!(
            T_BUDGET.load(Relaxed),
            2000 * MIB,
            "the map's loan went back with it"
        );
        assert_eq!(LOANS.load(Relaxed), 0);
        assert!(
            state()
                .as_ref()
                .is_some_and(|s| s.small.is_empty() && s.blocks.is_empty())
        );

        // The block alone fits the arena now: lent for, handed out, kept.
        let mut map = map_of(&[2 * PAGE as u64]);
        // SAFETY: as above.
        assert!(unsafe { alloc_map(map.as_mut_ptr()) });
        assert_eq!(T_USED.load(Relaxed), 2000 * MIB + 2 * PAGE as u64);
        assert_eq!(T_BUDGET.load(Relaxed), 2064 * MIB + 2 * PAGE as u64);
        assert_eq!(LOANS.load(Relaxed), 1);
        // SAFETY: as above.
        unsafe { free_map(map.as_mut_ptr()) };
        assert_eq!(T_USED.load(Relaxed), 2000 * MIB);

        *state() = None;
        // SAFETY: the test's reservation; nothing in it is handed out now.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// A slot given back while a storage read still writes it is not handed
    /// out again before the read is done, though a neighbour keeps its page;
    /// one that no read writes is, at once.
    #[test]
    fn a_slot_a_read_still_writes_is_not_handed_out_again() {
        use windows_sys::Win32::System::Memory::{
            MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        /// The address a read writes; none at 0.
        static READ: AtomicUsize = AtomicUsize::new(0);
        fn read_writes(at: usize, len: usize) -> bool {
            (at..at + len).contains(&READ.load(Relaxed))
        }
        const ONE: u64 = SLOT as u64;
        // One page of memory and of budget.
        let _serial = title_of_statics(0, PAGE as u64);
        let _ = IN_FLIGHT.set(read_writes);
        // SAFETY: a new reservation, the test's own.
        let base =
            unsafe { VirtualAlloc(std::ptr::null(), PAGE, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0, "the test's arena was reserved");
        *state() = Some(State::new(base, 1));
        // SAFETY: maps of the title's shape, the test's own for the calls.
        let (alloc, free) = (
            |map: &mut Vec<u8>| unsafe { alloc_map(map.as_mut_ptr()) },
            |map: &mut Vec<u8>| unsafe { free_map(map.as_mut_ptr()) },
        );
        let slot =
            |map: &[u8]| (usize::from_le_bytes(map[24..32].try_into().unwrap()) - base) / SLOT;
        for gpu in [false, true] {
            let map = |size| {
                if gpu {
                    map_of_kinds(&[], &[size])
                } else {
                    map_of(&[size])
                }
            };
            let (mut first, mut neighbour) = (map(ONE), map(ONE));
            assert!(alloc(&mut first) && alloc(&mut neighbour));
            assert_eq!((slot(&first), slot(&neighbour)), (0, 1));

            // No read: the lowest free slot, which is the one just given back.
            free(&mut first);
            assert!(alloc(&mut first));
            assert_eq!(slot(&first), 0);

            // A read of its last byte: the next slot, and the page fills up
            // around it.
            READ.store(base + SLOT - 1, Relaxed);
            free(&mut first);
            let (mut next, mut rest) = (map(ONE), map(13 * ONE));
            assert!(alloc(&mut next));
            assert_eq!(slot(&next), 2, "the slot a read writes was handed out");
            assert!(alloc(&mut rest));
            assert!(!alloc(&mut first), "the slot a read writes was handed out");
            // The read is done.
            READ.store(0, Relaxed);
            assert!(alloc(&mut first));
            assert_eq!(slot(&first), 0);

            // The page's last owner goes while a slot of it is written: the
            // page is not used again before the read is done either.
            READ.store(base, Relaxed);
            for map in [&mut first, &mut neighbour, &mut next, &mut rest] {
                free(map);
            }
            assert_eq!(T_USED.load(Relaxed), 0);
            assert!(!alloc(&mut first));
            READ.store(0, Relaxed);
            assert!(alloc(&mut first));
            free(&mut first);
            assert_eq!(T_USED.load(Relaxed), 0);
        }
        *state() = None;
        // SAFETY: the test's reservation; nothing in it is handed out now.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
