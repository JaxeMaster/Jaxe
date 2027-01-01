//! The submit path's zones in the profiler (builds that are its client,
//! `jaxe_tracy::ON`; nothing otherwise): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".

use jaxe_tracy::Zone;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Cumulative microseconds. The one-second and per-frame readers own independent baselines.
static PLACE_US: [AtomicU64; 26] = [const { AtomicU64::new(0) }; 26];

thread_local! {
    /// Currently active profiling bucket and its start timestamp on this thread.
    static PROF_ACTIVE: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
}

pub(crate) const NAMES: [&str; 26] = [
    "lock",
    "plan",
    "blocked",
    "sweep",
    "begin",
    "ask_once",
    "steps",
    "preludes",
    "flush",
    "snapshots",
    "pieces_send",
    "texture_send",
    "small_send",
    "card_before",
    "execute",
    "after",
    "sync",
    "queue",
    "join",
    "most",
    "land",
    "release",
    "present",
    "signal",
    "wait",
    "frame_wait",
];

pub(crate) fn place_idx(place: Place) -> usize {
    match place {
        Place::Lock => 0,
        Place::Plan => 1,
        Place::Blocked => 2,
        Place::Sweep => 3,
        Place::Begin => 4,
        Place::AskOnce => 5,
        Place::Steps => 6,
        Place::Preludes => 7,
        Place::Flush => 8,
        Place::Snapshots => 9,
        Place::PiecesSend => 10,
        Place::TextureSend => 11,
        Place::SmallSend => 12,
        Place::CardBefore => 13,
        Place::Execute => 14,
        Place::After => 15,
        Place::Sync => 16,
        Place::Queue => 17,
        Place::Join => 18,
        Place::Most => 19,
        Place::Land => 20,
        Place::Release => 21,
        Place::Present => 22,
        Place::Signal => 23,
        Place::Wait => 24,
        Place::FrameWait => 25,
    }
}

pub(crate) fn take_profile() -> [u64; 26] {
    static LAST: [AtomicU64; 26] = [const { AtomicU64::new(0) }; 26];
    let now = totals();
    std::array::from_fn(|i| now[i].saturating_sub(LAST[i].swap(now[i], Ordering::Relaxed)))
}

pub(crate) fn totals() -> [u64; 26] {
    std::array::from_fn(|i| PLACE_US[i].load(Ordering::Relaxed))
}

/// A place or stage that has a zone.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    TextureSend,
    SmallSend,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
}

fn of(place: Place) -> Zone {
    use jaxe_tracy::location as at;
    if !jaxe_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::SmallSend => at!("submit: small_send"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    zone: Option<Zone>,
    outer: Option<Zone>,
    prof_outer: Option<(usize, Instant)>,
}

fn account(idx: usize, start: Instant, end: Instant) {
    let us = end.saturating_duration_since(start).as_micros() as u64;
    PLACE_US[idx].fetch_add(us, Ordering::Relaxed);
    if us >= 500 {
        crate::queue_trace::span(NAMES[idx], start, end, 0);
    }
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    let now = Instant::now();
    let prof_outer = PROF_ACTIVE.with(|p| p.replace(Some((place_idx(place), now))));
    if let Some((outer_idx, outer_start)) = prof_outer {
        account(outer_idx, outer_start, now);
    }
    if !jaxe_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            prof_outer,
        };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened {
        zone: Some(zone),
        outer,
        prof_outer,
    }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    let now = Instant::now();
    let prof_outer = PROF_ACTIVE.with(|p| p.replace(Some((place_idx(Place::Lock), now))));
    if let Some((outer_idx, outer_start)) = prof_outer {
        account(outer_idx, outer_start, now);
    }
    if !jaxe_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            prof_outer,
        };
    }
    let zone = jaxe_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened {
        zone: Some(zone),
        outer,
        prof_outer,
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let now = Instant::now();
        let active = PROF_ACTIVE.with(|p| p.take());
        if let Some((idx, started)) = active {
            account(idx, started, now);
        }
        if let Some((outer_idx, _)) = self.prof_outer.take() {
            PROF_ACTIVE.with(|p| p.set(Some((outer_idx, now))));
        }
        if !jaxe_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        drop(STAGE.with(|s| s.take()));
        drop(self.zone.take());
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The next stage of a submission (or the next part of a place).
pub(crate) fn to(place: Place) {
    let now = Instant::now();
    let prev = PROF_ACTIVE.with(|p| p.replace(Some((place_idx(place), now))));
    if let Some((idx, started)) = prev {
        account(idx, started, now);
    }
    if !jaxe_tracy::ON {
        return;
    }
    drop(STAGE.with(|s| s.take()));
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone until it goes.
pub(crate) fn within(kind: Kind) -> Zone {
    use jaxe_tracy::location as at;
    if !jaxe_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    })
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}
