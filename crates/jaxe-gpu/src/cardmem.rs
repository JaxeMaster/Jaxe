//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`jaxe run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`jaxe run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!(
            "card memory: budget {} MB (--card-budget); the lower of it and the system's holds",
            b >> 20
        );
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a sixteenth of
    /// it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        // Controlled comparison only. Never reduce the real device's margin
        // or activate this on an ordinary release build.
        #[cfg(feature = "bench")]
        if self.budget == 7 << 30 && self.system >= 10 << 30 {
            static COMPARE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                std::env::var("JAXE_TEST_VRAM_GB").as_deref() == Ok("8")
                    && std::env::var("JAXE_BENCH_VRAM_31_32").as_deref() == Ok("1")
            });
            if *COMPARE {
                return self.budget - self.budget / 32;
            }
        }
        let target = self.budget.saturating_sub((self.budget / 16).max(MARGIN_LEAST));
        // `JAXE_VRAM_TARGET_PCT=<50..95>`: a lower target, as a share of the budget (8 GB cards: 88, from
        // victory-bogdy V1.8, where 94% ran close enough to the edge to hang the device and drop textures in bulk).
        match target_pct().or_else(auto::percent) {
            Some(pct) => target.min(self.budget / 100 * pct),
            None => target,
        }
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 512 << 20;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    shared: Option<(u64, u64)>,
    heaps: u64,
    copy_heaps: u64,
}

static LOOK: Mutex<Look> = Mutex::new(Look {
    frame: 0,
    at: None,
    figures: None,
    shared: None,
    heaps: 0,
    copy_heaps: 0,
});
/// The card's room under the target at the last look, with the count of
/// looks it is from, in one word ([`room`]): the count in the high 32 bits,
/// the room in the low 32 in [`ROOM_UNIT`]s, [`NO_FIGURES`] where the system
/// reports none. One word, so a reader never pairs one look's count with
/// another look's room: two words, however ordered, let a reader take the
/// count of one look and the room of the next. Before a look: count 0, no
/// figures.
static ROOM_LOOK: AtomicU64 = AtomicU64::new(NO_FIGURES as u64);
/// The room's unit in [`ROOM_LOOK`]: the pager's own (it counts its use in
/// 64 KiB). A room is rounded down to it, never up past what the look gave.
const ROOM_UNIT: u64 = 64 << 10;
const NO_FIGURES: u32 = u32::MAX;

/// A look that gave `room` (`None`: no figures), published in `word` in one
/// store with the next count of looks (wrapping at 32 bits; a count is only
/// compared with another for change).
fn publish_room(word: &AtomicU64, room: Option<u64>) {
    let units = room.map_or(NO_FIGURES, |r| {
        (r / ROOM_UNIT).min(u64::from(NO_FIGURES - 1)) as u32
    });
    let _ = word.fetch_update(std::sync::atomic::Ordering::Release, Relaxed, |w| {
        Some(((w >> 32).wrapping_add(1) & 0xFFFF_FFFF) << 32 | u64::from(units))
    });
}

/// The count of looks and the room (`None`: no figures) in `word`, both of
/// one look ([`publish_room`]).
fn read_room(word: &AtomicU64) -> (u64, Option<u64>) {
    let w = word.load(std::sync::atomic::Ordering::Acquire);
    let units = w as u32;
    (
        w >> 32,
        (units != NO_FIGURES).then(|| u64::from(units) * ROOM_UNIT),
    )
}

/// The card's room under the target as of the last look ([`ROOM_LOOK`]),
/// `None` where the system reports no figures, with the count of looks it
/// is from: without a look, for a caller under a lock of the title's, which
/// a look (this module's lock, the system's figures, the heaps' count)
/// must not be taken under (`crate::pager`'s loan). The room is the card's
/// free memory under the target past everything on it now, whoever's.
pub(crate) fn room() -> (u64, Option<u64>) {
    read_room(&ROOM_LOOK)
}

/// A look at the card that gave `room` (`None`: no figures), for tests.
#[cfg(test)]
pub(crate) fn set_room(room: Option<u64>) {
    publish_room(&ROOM_LOOK, room);
}

struct Sample {
    figures: Option<Figures>,
    heaps: u64,
    shared: Option<(u64, u64)>,
    placed: u64,
    copy_heaps: u64,
}

impl Sample {
    /// Only charge growth since DXGI was queried. Reservation includes
    /// in-flight heaps, even ones whose creation began before this sample.
    fn copy_growth(&self) -> u64 {
        crate::heaps::copies::reserved().saturating_sub(self.copy_heaps)
    }
}

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none.
fn look() -> Sample {
    let frame = crate::frame::current();
    let mut l = LOOK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Capture placements before releasing LOOK. A refresh resets the
    // counter, so reading it afterwards could pair two different frames.
    let sample = |l: &Look| Sample {
        figures: l.figures,
        heaps: l.heaps,
        copy_heaps: l.copy_heaps,
        shared: l.shared,
        placed: PLACED_SINCE.load(Relaxed),
    };
    if l.at
        .is_some_and(|at| l.frame == frame && at.elapsed() < HELD)
    {
        return sample(&l);
    }
    let asked = ASKED.load(Relaxed);
    // Take the baseline before DXGI. A heap created during the query
    // can be counted conservatively for one sample, never missed.
    l.copy_heaps = crate::heaps::copies::published();
    // With concurrent reservations, a texture block can become visible
    // between the DXGI sample and the final heap query. Take its baseline
    // first so it cannot disappear from both accounts.
    let texture_baseline = jaxe_core::config::driving().memory
        .then(|| crate::texheap::bytes().map_or(0, |[heaps, _]| heaps));
    let groups = crate::host::host().and_then(|h| h.video_memory());
    l.shared = groups.map(|[_, _, budget, used]| (used, budget));
    l.figures = groups.map(|[system, used, ..]| Figures {
        budget: if asked == 0 { system } else { system.min(asked) },
        system,
        used,
    });
    l.heaps = texture_baseline.unwrap_or_else(|| crate::texheap::bytes().map_or(0, |[heaps, _]| heaps));
    publish_room(
        &ROOM_LOOK,
        l.figures.map(|f| f.target().saturating_sub(f.used)),
    );
    PLACED_SINCE.store(0, Relaxed);
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    sample(&l)
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().figures
}

/// The texture detail the player asked for (`jaxe_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/jaxe` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice; read at every band the title
/// chooses.
pub fn texture_drop() -> u32 {
    TEXTURE_DROP.load(Relaxed) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

pub(crate) mod auto;
pub(crate) mod rx6000;
pub(crate) mod radeon;

/// Additional distance-aware reduction for the band selected by the title.
pub fn texture_drop_for_band(band: u32) -> u32 {
    auto::drop_at(band, texture_drop())
}

/// Request one finer band at sustained speed only for middle distances.
/// Never promote the far field or override manual or adaptive reductions.
pub fn streaming_band(band: u32) -> u32 {
    let manual = texture_drop();
    let moving = matches!(band, 1 | 2) && crate::dlssfg::travel::moving()
        && manual == 0 && auto::level() == 0
        && room().1.is_some_and(|bytes| bytes >= 512 << 20);
    select_band(band, moving, auto::drop_at(band, manual))
}

fn select_band(band: u32, promote: bool, drop: u32) -> u32 {
    if promote && drop == 0 && matches!(band, 1 | 2) {
        band + 1
    } else {
        band.saturating_sub(drop)
    }
}

#[test]
fn driving_does_not_promote_the_far_field_or_cancel_a_drop() {
    let bands = [0, 1, 2, 3];
    assert_eq!(bands.map(|b| select_band(b, true, 0)), [0, 2, 3, 3]);
    assert_eq!(bands.map(|b| select_band(b, true, 1)), [0, 0, 1, 2]);
    assert_eq!(bands.map(|b| select_band(b, false, 0)), bands);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        jaxe_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

fn growth_fits(used: u64, target: u64, grown: u64, placed: u64, copies: u64, bytes: u64) -> bool {
    u128::from(used) + u128::from(grown) + u128::from(placed) + u128::from(copies)
        + u128::from(bytes) <= u128::from(target)
}

// Cover the gap between granting growth and the allocator publishing the
// block. The slow mandatory placement fallback is never denied. Multiple
// callers can take pieces from one block so this is deliberately conservative.
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Growth<'a> {
    pending: &'a AtomicU64,
    bytes: u64,
}

impl Drop for Growth<'_> {
    fn drop(&mut self) {
        self.pending.fetch_sub(self.bytes, std::sync::atomic::Ordering::Release);
    }
}

fn reserve_growth(
    pending: &AtomicU64,
    bytes: u64,
    mut fits: impl FnMut(u64) -> bool,
) -> Option<Growth<'_>> {
    use std::sync::atomic::Ordering::{Acquire, AcqRel};
    let mut before = pending.load(Acquire);
    loop {
        let total = before.checked_add(bytes)?;
        if !fits(total) {
            return None;
        }
        match pending.compare_exchange_weak(before, total, AcqRel, Acquire) {
            Ok(_) => return Some(Growth { pending, bytes }),
            Err(actual) => before = actual,
        }
    }
}

pub(crate) fn reserve_texture(bytes: u64) -> Option<Growth<'static>> {
    reserve_growth(&IN_FLIGHT, bytes, fits_texture)
}

pub(crate) fn pending_textures() -> u64 {
    IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire)
}

#[test]
fn pending_texture_blocks_compete_and_failure_releases_the_reservation() {
    let count = AtomicU64::new(0);
    let fits = |bytes| growth_fits(40, 100, 8, 8, 12, bytes);
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..8).map(|_| {
            s.spawn(|| reserve_growth(&count, 16, fits))
        }).collect();
        let held: Vec<_> = workers.into_iter().filter_map(|w| w.join().unwrap()).collect();
        assert_eq!(held.len(), 2);
        assert!(reserve_growth(&count, u64::MAX, |_| true).is_none());
    });
    assert_eq!(count.load(Relaxed), 0);
    assert!(reserve_growth(&count, 32, fits).is_some());
}

pub(crate) fn may_grow(bytes: u64) -> bool {
    pending_textures().checked_add(bytes).is_some_and(fits_texture)
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// texture and copy heap growth plus direct placements since the look, stays under the
/// target. With no figures, they may.
fn fits_texture(bytes: u64) -> bool {
    let sample = look();
    let Some(f) = sample.figures else {
        return true;
    };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(sample.heaps));
    auto::level() == 0 && growth_fits(f.used, f.target(), grown, sample.placed, sample.copy_growth(), bytes)
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under nine tenths of the budget (four fifths under [`SMALL_BUDGET`]).
/// Copies are made as the world loads, before its textures and targets are
/// on the card: the rest is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let sample = look();
    let Some(f) = sample.figures else { return true };
    // For [`RESET_GRACE`] after a frame reset other than the first (upscaler or its quality changed mid-game) the
    // line is the target, by the use at the reset: the title makes its render-size set again while the old one is
    // still released, so the use is past the budget for seconds and every copy went to PC memory for the rest of
    // the run (31-33 fps before the change, 19 after). From larp 1.3.2-rc.4; `JAXE_PLACE_AT_RESET=0` turns it off.
    if let Some((at_reset, baseline)) = after_reset() {
        let growth = if at_reset < f.used {
            crate::heaps::copies::reserved().saturating_sub(baseline)
        } else {
            sample.copy_growth()
        };
        let may = reserve_placement(&PLACED_SINCE_RESET, f.used.min(at_reset), f.target().saturating_sub(growth), bytes);
        if may {
            PLACED_SINCE.fetch_add(bytes, Relaxed);
        }
        return may;
    }
    let limit = if auto::enabled() {
        // By default keep the live check through a settings reset. Use the same
        // reserve as the streaming controller when frame generation is active.
        place_limit(f).saturating_sub(auto::fg_reserve())
    } else {
        place_limit(f)
    };
    reserve_placement(&PLACED_SINCE, f.used, limit.saturating_sub(sample.copy_growth()), bytes)
}

const RESET_GRACE: std::time::Duration = std::time::Duration::from_secs(20);
static RESETS: AtomicU64 = AtomicU64::new(0);
static GRACE: std::sync::Mutex<Option<(std::time::Instant, u64, u64)>> = std::sync::Mutex::new(None);
static PLACED_SINCE_RESET: AtomicU64 = AtomicU64::new(0);

/// The title's frame reset (`crate::dlss::resetting`): after the first, copies are placed by the use before it for
/// [`RESET_GRACE`] ([`may_place`]).
pub(crate) fn frame_reset() {
    static OVERRIDE: std::sync::LazyLock<Option<bool>> = std::sync::LazyLock::new(|| {
        std::env::var("JAXE_PLACE_AT_RESET").ok().and_then(|v| match v.trim() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        })
    });
    let n = RESETS.fetch_add(1, Relaxed) + 1;
    if n < 2 || !OVERRIDE.unwrap_or_else(|| !auto::enabled()) {
        return;
    }
    let sample = look();
    let Some(f) = sample.figures else { return };
    PLACED_SINCE_RESET.store(0, Relaxed);
    *GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((std::time::Instant::now(), f.used, sample.copy_heaps));
    tracing::info!(
        "card memory: frame reset {n} at a use of {} MB of a target of {} MB: for {} s copies of title memory are \
         placed on the card up to the target",
        f.used >> 20,
        f.target() >> 20,
        RESET_GRACE.as_secs()
    );
}

/// The use at the last frame reset, while within [`RESET_GRACE`] of it.
fn after_reset() -> Option<(u64, u64)> {
    let g = GRACE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    g.and_then(|(at, used, baseline)| (at.elapsed() < RESET_GRACE).then_some((used, baseline)))
}

fn place_limit(f: Figures) -> u64 {
    let tenths = if f.budget < SMALL_BUDGET { 8 } else { 9 };
    f.target().min(f.budget / 10 * tenths)
}

/// Under this budget (8 GB cards) placing past four fifths stalls the card
/// for seconds. Over it, four fifths left a 16 GB card with desktop apps
/// open (11.6 GB budget) pushing live copies into PC memory while driving.
const SMALL_BUDGET: u64 = 9 << 30;

/// Takes `bytes` of the room under `limit` past `used` and what `placed`
/// holds, in one step: two threads that test and add apart can both take the
/// last of it.
fn reserve_placement(placed: &AtomicU64, used: u64, limit: u64, bytes: u64) -> bool {
    placed
        .fetch_update(Relaxed, Relaxed, |current| {
            let next = current.checked_add(bytes)?;
            (next <= limit.checked_sub(used)?).then_some(next)
        })
        .is_ok()
}

#[cfg(test)]
mod placement_budget_tests {
    use super::*;

    #[test]
    fn only_one_racing_request_can_take_the_last_bytes() {
        let placed = AtomicU64::new(0);
        let barrier = std::sync::Barrier::new(8);
        let winners = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        reserve_placement(&placed, 16, 24, 8)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| usize::from(w.join().unwrap()))
                .sum::<usize>()
        });
        assert_eq!(winners, 1);
        assert_eq!(placed.load(Relaxed), 8);
        assert!(!reserve_placement(&placed, 25, 24, 0));
        assert!(!reserve_placement(&placed, 0, u64::MAX, u64::MAX));
    }
}

/// Share the alias pool on all adapters. The launcher can disable this
/// for the lighting diagnostic or the water-tint workaround.
pub(crate) fn share_pool() -> bool {
    static SHARE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("JAXE_ALIAS_SHARE").as_deref() != Ok("0")
    });
    *SHARE
}

/// Whether the small host copies are packed into heaps they share
/// (`crate::copyheaps`): on an AMD card whose budget is under
/// [`SHARE_UNDER`] ([`packs_on`]), where a committed buffer of 64 KiB takes
/// 256 KiB. Packing saves memory and nothing else, so other cards make each
/// copy committed. `JAXE_PACK_COPIES=1` or `0` says it for the run, whatever
/// the card. Ported from a fork of this layer (GPL-3.0-or-later).
pub(crate) fn pack_copies() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("JAXE_PACK_COPIES").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    static BY_CARD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_CARD.get() {
        Some(&pack) => pack,
        None => figures().is_some_and(|f| {
            *BY_CARD
                .get_or_init(|| packs_on(crate::host::host().is_some_and(|h| h.is_amd()), f.budget))
        }),
    })
}

/// [`pack_copies`]' rule by the card: an AMD card's, with a budget under
/// [`SHARE_UNDER`].
fn packs_on(amd: bool, budget: u64) -> bool {
    amd && budget < SHARE_UNDER
}

/// Budget threshold for small AMD copy heaps, independent of the alias pool.
const SHARE_UNDER: u64 = 17 << 30;

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded"
            .to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES
        .iter()
        .map(|&(class, name)| format!("{name} {}", mb(by[class as usize])))
        .collect::<Vec<_>>()
        .join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB, {} MB in heaps of one texture",
            mb(crate::texheap::block()),
            mb(all.saturating_sub(pooled))
        )
    });
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system {
            " (--card-budget)"
        } else {
            ""
        },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn growth_accounts_for_placements_since_the_same_sample() {
        assert!(growth_fits(7000, 7200, 64, 72, 0, 64));
        assert!(!growth_fits(7000, 7200, 64, 73, 0, 64));
        assert!(growth_fits(7073, 7201, 64, 0, 0, 64));
        assert!(growth_fits(7000, 7200, 64, 64, 8, 64));
        assert!(!growth_fits(7000, 7200, 64, 64, 9, 64));
        assert!(!growth_fits(u64::MAX, u64::MAX, 0, 1, 0, 0));
        assert!(!growth_fits(1, u64::MAX, 0, 0, u64::MAX, 0));
    }

    #[test]
    fn copies_are_packed_only_on_an_amd_card_under_the_share_line() {
        let gb = |n: u64| n << 30;
        assert!(packs_on(true, gb(6) + (512 << 20)));
        assert!(packs_on(true, SHARE_UNDER - 1));
        assert!(!packs_on(true, SHARE_UNDER));
        assert!(!packs_on(false, gb(6)));
    }

    #[test]
    fn small_cards_place_to_80_percent_large_to_90() {
        const GIB: u64 = 1 << 30;
        let f8 = Figures {
            budget: 7 * GIB,
            system: 7 * GIB,
            used: 0,
        };
        assert_eq!(f8.reserve(), (7 * GIB) / 16);
        assert_eq!(place_limit(f8), (7 * GIB) / 10 * 8);

        let f16 = Figures {
            budget: 15 * GIB,
            system: 15 * GIB,
            used: 0,
        };
        assert_eq!(f16.reserve(), RESERVE_MOST);
        assert_eq!(place_limit(f16), (15 * GIB) / 10 * 9);
        // 16 GB card with ~4 GB taken by desktop apps.
        let busy16 = Figures {
            budget: 11_600 << 20,
            system: 15 * GIB,
            used: 0,
        };
        assert_eq!(place_limit(busy16), (11_600u64 << 20) / 10 * 9);
        const _: () = {
            assert!(16 * GIB < SHARE_UNDER);
            assert!(17 * GIB >= SHARE_UNDER);
        };
    }

    #[test]
    fn a_look_is_read_with_its_own_room() {
        let word = AtomicU64::new(NO_FIGURES as u64);
        assert_eq!(read_room(&word), (0, None));
        publish_room(&word, Some(300 << 20));
        assert_eq!(read_room(&word), (1, Some(300 << 20)));
        // Rounded down to the pager's 64 KiB, never up past what was seen.
        publish_room(&word, Some((1 << 20) + 1));
        assert_eq!(read_room(&word), (2, Some(1 << 20)));
        publish_room(&word, None);
        assert_eq!(read_room(&word), (3, None));
        // More room than the word holds: the most it holds, still a room.
        publish_room(&word, Some(u64::MAX));
        assert_eq!(
            read_room(&word),
            (4, Some(u64::from(NO_FIGURES - 1) * ROOM_UNIT))
        );
        // The count wraps at 32 bits.
        word.store((0xFFFF_FFFF << 32) | u64::from(NO_FIGURES), Relaxed);
        publish_room(&word, Some(ROOM_UNIT));
        assert_eq!(read_room(&word), (0, Some(ROOM_UNIT)));
    }

    /// The room of the look with `count`, for the race test: a function of
    /// the count, so a read that pairs one look's count with another's room
    /// shows.
    fn room_of(count: u64) -> u64 {
        (count % 4093 + 1) * ROOM_UNIT
    }

    /// Review on #2203: a reader must never take one look's count with
    /// another look's room. A writer publishes looks whose room is a
    /// function of their count while readers on other threads check every
    /// read against it; one word leaves no state between a look's room and
    /// its count for a reader to fall into.
    #[test]
    fn a_reader_never_pairs_one_looks_count_with_anothers_room() {
        static WORD: AtomicU64 = AtomicU64::new(NO_FIGURES as u64);
        static DONE: AtomicBool = AtomicBool::new(false);
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let readers: Vec<_> = (0..3)
            .map(|_| {
                std::thread::spawn(|| {
                    let (mut reads, mut last) = (0u64, 0u64);
                    STARTED.fetch_add(1, Relaxed);
                    while !DONE.load(Relaxed) {
                        let (count, room) = read_room(&WORD);
                        if count == 0 {
                            assert_eq!(room, None, "before the first look");
                        } else {
                            assert_eq!(
                                room,
                                Some(room_of(count)),
                                "look {count} read with another look's room"
                            );
                        }
                        assert!(count >= last, "a look read before one already read");
                        last = count;
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();
        // Under a loaded test run the writer could finish before a reader is scheduled.
        while STARTED.load(Relaxed) == 0 {
            std::thread::yield_now();
        }
        for count in 1..=200_000 {
            publish_room(&WORD, Some(room_of(count)));
        }
        DONE.store(true, Relaxed);
        let reads: u64 = readers
            .into_iter()
            .map(|r| r.join().expect("a reader held"))
            .sum();
        assert!(reads > 0);
        assert_eq!(read_room(&WORD), (200_000, Some(room_of(200_000))));
    }
}

/// `JAXE_VRAM_TARGET_PCT` (50 to 95), read once.
fn target_pct() -> Option<u64> {
    static PCT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *PCT.get_or_init(|| {
        let pct = std::env::var("JAXE_VRAM_TARGET_PCT").ok()?.trim().parse::<u64>().ok()?.clamp(50, 95);
        tracing::info!(pct, "card memory: target {pct}% of the budget at most (JAXE_VRAM_TARGET_PCT)");
        Some(pct)
    })
}
