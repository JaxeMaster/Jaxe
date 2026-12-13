//! The other player on the minimap and the pause map, and a waypoint shared between the two.
//!
//! Pure state, no natives: [`Blips::step`] is told once a tick where the other player is and
//! returns what the game glue is to do ([`Act`]); the glue calls back with what happened
//! ([`Blips::made`], [`Blips::gone`]). The blip follows the *reported position* (a coordinate
//! blip moved each tick), not the ghost or the copy car, so it also shows when they are too far
//! away for either to exist, and nothing here depends on an entity's lifetime.
//!
//! Nothing here is checked in the game yet: see `research` notes (feasibility-blips.md).

/// What the icon stands for. A change of kind is a new blip (no restyle native is relied on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The other player on foot.
    Foot,
    /// The other player in a vehicle.
    Car,
}

/// Where the other player is, as last reported.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub pos: [f32; 3],
    /// Radians.
    pub heading: f32,
    pub in_vehicle: bool,
}

/// What the game glue is to do. Handles are the game's raw blip handles.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Add a blip of `kind` at `pos`, then call [`Blips::made`] (or [`Blips::failed`]).
    Create {
        kind: Kind,
        pos: [f32; 3],
        heading: f32,
    },
    /// SET_BLIP_COORDS.
    Move {
        handle: u64,
        pos: [f32; 3],
        heading: f32,
    },
    /// REMOVE_BLIP.
    Remove { handle: u64 },
}

/// A blip is not moved for less than this (metres)...
pub const MOVE_MIN_M: f32 = 0.5;
/// ...nor more often than this, but it is at least this often when it has moved at all.
pub const MOVE_EVERY_MS: u64 = 100;
/// After a failed add (or a blip found gone) the next try is this much later.
pub const RETRY_MS: u64 = 2000;
/// ...and after this many in a row co-op gives up blips for the run.
pub const MAX_FAILS: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
enum Slot {
    /// None wanted or none yet; the next try not before `retry_ms`.
    Empty { retry_ms: u64 },
    /// Asked for; the glue has not said how it went.
    Asked { kind: Kind },
    Live {
        handle: u64,
        kind: Kind,
        pos: [f32; 3],
        heading: f32,
        at_ms: u64,
    },
    /// Given up for this run.
    Off,
}

/// The one blip for the other player.
#[derive(Debug)]
pub struct Blips {
    slot: Slot,
    fails: u32,
}

impl Default for Blips {
    fn default() -> Self {
        Self::new()
    }
}

impl Blips {
    pub fn new() -> Self {
        Self {
            slot: Slot::Empty { retry_ms: 0 },
            fails: 0,
        }
    }

    /// The handle of the live blip, if any.
    pub fn handle(&self) -> Option<u64> {
        match self.slot {
            Slot::Live { handle, .. } => Some(handle),
            _ => None,
        }
    }

    /// Once a tick. `want` is where the other player is, or None when there is none to show:
    /// not connected, timed out, co-op off, or blips turned off in the config.
    pub fn step(&mut self, now: u64, want: Option<&Target>) -> Vec<Act> {
        let mut acts = Vec::new();
        let slot = std::mem::replace(&mut self.slot, Slot::Off);
        self.slot = match (slot, want) {
            (Slot::Off, _) => Slot::Off,
            // Nothing wanted: take down what there is. (A blip asked for but not yet answered
            // is dealt with in `made`.)
            (Slot::Live { handle, .. }, None) => {
                acts.push(Act::Remove { handle });
                Slot::Empty { retry_ms: 0 }
            }
            (Slot::Empty { .. }, None) => Slot::Empty { retry_ms: 0 },
            (Slot::Asked { kind }, _) => Slot::Asked { kind },
            (Slot::Empty { retry_ms }, Some(t)) => {
                if now < retry_ms {
                    Slot::Empty { retry_ms }
                } else {
                    let kind = kind_of(t);
                    acts.push(Act::Create {
                        kind,
                        pos: t.pos,
                        heading: t.heading,
                    });
                    Slot::Asked { kind }
                }
            }
            (
                Slot::Live {
                    handle,
                    kind,
                    pos,
                    heading,
                    at_ms,
                },
                Some(t),
            ) => {
                if kind_of(t) != kind {
                    // On or off a vehicle: a new blip with the other icon.
                    acts.push(Act::Remove { handle });
                    Slot::Empty { retry_ms: 0 }
                } else if due(pos, heading, at_ms, t, now) {
                    acts.push(Act::Move {
                        handle,
                        pos: t.pos,
                        heading: t.heading,
                    });
                    Slot::Live {
                        handle,
                        kind,
                        pos: t.pos,
                        heading: t.heading,
                        at_ms: now,
                    }
                } else {
                    Slot::Live {
                        handle,
                        kind,
                        pos,
                        heading,
                        at_ms,
                    }
                }
            }
        };
        acts
    }

    /// The glue's answer to [`Act::Create`]: the add worked and gave `handle`.
    /// Returns a removal if the blip is no longer wanted by the time it exists (`still_wanted`).
    pub fn made(
        &mut self,
        now: u64,
        handle: u64,
        pos: [f32; 3],
        heading: f32,
        still_wanted: bool,
    ) -> Option<Act> {
        let Slot::Asked { kind } = self.slot else {
            return None;
        };
        self.fails = 0;
        if still_wanted && handle != 0 {
            self.slot = Slot::Live {
                handle,
                kind,
                pos,
                heading,
                at_ms: now,
            };
            None
        } else {
            self.slot = Slot::Empty { retry_ms: 0 };
            (handle != 0).then_some(Act::Remove { handle })
        }
    }

    /// The glue's answer to [`Act::Create`]: no blip (handle 0, or the native is missing).
    pub fn failed(&mut self, now: u64) {
        if !matches!(self.slot, Slot::Asked { .. }) {
            return;
        }
        self.fails += 1;
        self.slot = if self.fails >= MAX_FAILS {
            Slot::Off
        } else {
            Slot::Empty {
                retry_ms: now + RETRY_MS,
            }
        };
    }

    /// DOES_BLIP_EXIST said no for the live blip (the game dropped it: a script ended, a load).
    pub fn gone(&mut self, now: u64) {
        if matches!(self.slot, Slot::Live { .. }) {
            self.slot = Slot::Empty {
                retry_ms: now + 500,
            };
        }
    }

    /// Co-op is switching off or the game is going: the removal due, and nothing after.
    pub fn shutdown(&mut self) -> Option<Act> {
        let act = self.handle().map(|handle| Act::Remove { handle });
        self.slot = Slot::Off;
        act
    }
}

fn kind_of(t: &Target) -> Kind {
    if t.in_vehicle { Kind::Car } else { Kind::Foot }
}

fn due(pos: [f32; 3], heading: f32, at_ms: u64, t: &Target, now: u64) -> bool {
    if now.saturating_sub(at_ms) < MOVE_EVERY_MS {
        return false;
    }
    let d = ((t.pos[0] - pos[0]).powi(2) + (t.pos[1] - pos[1]).powi(2)).sqrt();
    // Half a degree is the least turn worth a call.
    d >= MOVE_MIN_M || angle_diff(t.heading, heading).abs() > 0.009
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let d = (a - b).rem_euclid(tau);
    if d > std::f32::consts::PI { d - tau } else { d }
}

// ---------------------------------------------------------------------------
// Shared waypoint
// ---------------------------------------------------------------------------

/// A waypoint on the pause map, as shared: only the ground position matters (z is the receiver's).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Way {
    pub x: f32,
    pub y: f32,
}

/// What to send or do about the waypoint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WayAct {
    /// A reliable event to the other side: waypoint set here (`Some`) or cleared (`None`).
    Send(Option<Way>),
    /// Set the local waypoint (SET_NEW_WAYPOINT_AT_COORD) / clear it (SET_WAYPOINT_OFF).
    Apply(Option<Way>),
}

/// A waypoint dragged about is sent once it has stood still this long.
pub const WAY_SETTLE_MS: u64 = 400;

/// Tracks the local waypoint, so a change is sent once and a waypoint that came from the other
/// side is not sent back.
#[derive(Debug, Default)]
pub struct Waypoints {
    /// What was last sent or applied: the local waypoint is compared with it.
    synced: Option<Way>,
    /// A change seen and since when (for the settle time).
    seen: Option<(Option<Way>, u64)>,
}

impl Waypoints {
    pub fn new() -> Self {
        Self::default()
    }

    /// Once a tick (or a few times a second): the local waypoint as read (`None` when
    /// IS_WAYPOINT_ACTIVE is false).
    pub fn local(&mut self, now: u64, local: Option<Way>) -> Option<WayAct> {
        if same(local, self.synced) {
            self.seen = None;
            return None;
        }
        match self.seen {
            Some((was, since)) if same(was, local) => {
                if now.saturating_sub(since) >= WAY_SETTLE_MS {
                    self.synced = local;
                    self.seen = None;
                    return Some(WayAct::Send(local));
                }
            }
            _ => self.seen = Some((local, now)),
        }
        None
    }

    /// The other side set or cleared theirs: what to do here. Remembered so the next
    /// [`Waypoints::local`] read of it is no change.
    pub fn remote(&mut self, way: Option<Way>) -> WayAct {
        self.synced = way;
        self.seen = None;
        WayAct::Apply(way)
    }

    /// A new connection: the other side knows none of it.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The game stores a waypoint with float error and snaps it to the map: equal to a metre.
fn same(a: Option<Way>, b: Option<Way>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn foot(x: f32) -> Target {
        Target {
            pos: [x, 0.0, 0.0],
            heading: 0.0,
            in_vehicle: false,
        }
    }
    fn car(x: f32) -> Target {
        Target {
            pos: [x, 0.0, 0.0],
            heading: 0.0,
            in_vehicle: true,
        }
    }
    fn live(b: &mut Blips, now: u64, t: &Target, handle: u64) {
        let acts = b.step(now, Some(t));
        assert!(matches!(acts[..], [Act::Create { .. }]));
        assert_eq!(b.made(now, handle, t.pos, t.heading, true), None);
    }

    #[test]
    fn nothing_wanted_nothing_done() {
        let mut b = Blips::new();
        assert!(b.step(0, None).is_empty());
        assert_eq!(b.handle(), None);
    }

    #[test]
    fn made_once_then_moved_not_remade() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        assert_eq!(b.handle(), Some(7));
        // Still: nothing. Moved a little: nothing. Moved enough, in time: a move.
        assert!(b.step(200, Some(&foot(0.0))).is_empty());
        assert!(b.step(300, Some(&foot(0.2))).is_empty());
        assert_eq!(
            b.step(400, Some(&foot(3.0))),
            vec![Act::Move {
                handle: 7,
                pos: [3.0, 0.0, 0.0],
                heading: 0.0
            }]
        );
        // Too soon after that one.
        assert!(b.step(450, Some(&foot(9.0))).is_empty());
        assert_eq!(b.step(500, Some(&foot(9.0))).len(), 1);
    }

    #[test]
    fn a_turn_alone_is_a_move() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        let mut t = foot(0.0);
        t.heading = 1.0;
        assert_eq!(b.step(500, Some(&t)).len(), 1);
        // 2 pi - 0.001 and 0.001 are the same way.
        let mut t2 = foot(0.0);
        t2.heading = std::f32::consts::TAU - 0.001;
        let mut u = foot(0.0);
        u.heading = 0.001;
        let mut b = Blips::new();
        live(&mut b, 0, &t2, 7);
        assert!(b.step(500, Some(&u)).is_empty());
    }

    #[test]
    fn into_a_car_is_a_new_blip() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        assert_eq!(
            b.step(100, Some(&car(0.0))),
            vec![Act::Remove { handle: 7 }]
        );
        assert_eq!(b.handle(), None);
        let acts = b.step(110, Some(&car(0.0)));
        assert_eq!(
            acts,
            vec![Act::Create {
                kind: Kind::Car,
                pos: [0.0, 0.0, 0.0],
                heading: 0.0
            }]
        );
        b.made(110, 8, [0.0; 3], 0.0, true);
        assert_eq!(b.handle(), Some(8));
    }

    #[test]
    fn removed_when_no_longer_wanted() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        assert_eq!(b.step(100, None), vec![Act::Remove { handle: 7 }]);
        assert!(b.step(200, None).is_empty());
        // And back again when wanted.
        assert_eq!(b.step(300, Some(&foot(1.0))).len(), 1);
    }

    #[test]
    fn an_answer_that_comes_too_late_is_removed() {
        let mut b = Blips::new();
        assert_eq!(b.step(0, Some(&foot(0.0))).len(), 1);
        // Disconnected meanwhile: no second create while asked, and the answer is undone.
        assert!(b.step(1, None).is_empty());
        assert_eq!(
            b.made(2, 9, [0.0; 3], 0.0, false),
            Some(Act::Remove { handle: 9 })
        );
        assert_eq!(b.handle(), None);
    }

    #[test]
    fn failures_back_off_then_give_up() {
        let mut b = Blips::new();
        let mut now = 0;
        for i in 0..MAX_FAILS {
            assert_eq!(b.step(now, Some(&foot(0.0))).len(), 1, "try {i}");
            b.failed(now);
            // Not again at once.
            assert!(b.step(now + 1, Some(&foot(0.0))).is_empty());
            now += RETRY_MS;
        }
        assert!(
            b.step(now + 10_000, Some(&foot(0.0))).is_empty(),
            "given up"
        );
    }

    #[test]
    fn a_blip_the_game_dropped_is_made_again() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        b.gone(1000);
        assert!(b.step(1100, Some(&foot(0.0))).is_empty());
        assert_eq!(b.step(1500, Some(&foot(0.0))).len(), 1);
    }

    #[test]
    fn shutdown_removes_and_stays_off() {
        let mut b = Blips::new();
        live(&mut b, 0, &foot(0.0), 7);
        assert_eq!(b.shutdown(), Some(Act::Remove { handle: 7 }));
        assert!(b.step(100, Some(&foot(0.0))).is_empty());
        assert_eq!(b.shutdown(), None);
    }

    fn way(x: f32, y: f32) -> Way {
        Way { x, y }
    }

    #[test]
    fn a_waypoint_is_sent_once_after_it_settles() {
        let mut w = Waypoints::new();
        assert_eq!(w.local(0, None), None);
        assert_eq!(w.local(100, Some(way(10.0, 10.0))), None);
        // Dragged: the clock starts again.
        assert_eq!(w.local(300, Some(way(50.0, 10.0))), None);
        assert_eq!(w.local(600, Some(way(50.0, 10.0))), None);
        assert_eq!(
            w.local(700, Some(way(50.0, 10.0))),
            Some(WayAct::Send(Some(way(50.0, 10.0))))
        );
        assert_eq!(w.local(800, Some(way(50.0, 10.0))), None);
        // Cleared.
        assert_eq!(w.local(900, None), None);
        assert_eq!(w.local(1400, None), Some(WayAct::Send(None)));
    }

    #[test]
    fn a_waypoint_from_the_other_side_is_not_sent_back() {
        let mut w = Waypoints::new();
        assert_eq!(
            w.remote(Some(way(5.0, 5.0))),
            WayAct::Apply(Some(way(5.0, 5.0)))
        );
        // The game read back with a little error.
        assert_eq!(w.local(0, Some(way(5.3, 4.8))), None);
        assert_eq!(w.local(1000, Some(way(5.3, 4.8))), None);
        // Cleared there, cleared here: still nothing to send.
        assert_eq!(w.remote(None), WayAct::Apply(None));
        assert_eq!(w.local(2000, None), None);
        assert_eq!(w.local(3000, None), None);
    }

    #[test]
    fn reset_forgets() {
        let mut w = Waypoints::new();
        w.remote(Some(way(1.0, 1.0)));
        w.reset();
        // A waypoint still set here is news to a new peer.
        assert_eq!(w.local(0, Some(way(1.0, 1.0))), None);
        assert_eq!(
            w.local(500, Some(way(1.0, 1.0))),
            Some(WayAct::Send(Some(way(1.0, 1.0))))
        );
    }
}
