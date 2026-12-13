//! Who owns which crowd entity: the rule and the handover, with no game calls.
//!
//! Each player owns the crowd near them (the owner's game simulates it and sends
//! it as `CROWD` entries; the other shows copies). Where both are close the host
//! owns it. An entity that walks or drives from one zone to the other is handed
//! over in three reliable messages: `Offer` (the owner), `Take` (the other, which
//! has a copy to take it from), `Done` (the owner, now a copy). The ids never
//! change: an id is minted by the side that first sent it ([`minted_by`]) and keeps
//! that number across owners.
//!
//! Two pieces:
//! - [`zone_owner`]: the pure rule, with a margin so an entity near the edge does not
//!   change hands back and forth;
//! - [`Owners`]: one side's table of who owns each id and the state of each handover.
//!
//! The module is not wired in. `game.rs` would ask [`Owners::is_mine`] before sending
//! an entry, feed it the messages that arrive, and do what the [`Out`]s say.

use std::collections::HashMap;

/// The two players. The host is the tie-breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Host,
    Guest,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Host => Self::Guest,
            Self::Guest => Self::Host,
        }
    }
}

/// A player owns what is within this of them, once it comes that close.
pub const OWN_ENTER_M: f32 = 60.0;
/// ...and keeps it until it is farther than this (more than [`OWN_ENTER_M`]).
pub const OWN_EXIT_M: f32 = 80.0;
/// An entity just handed over is not handed back for this long.
pub const DWELL_MS: u64 = 4000;
/// An offer not answered, or refused, is dropped; the entity is not offered again for this long.
pub const OFFER_TIMEOUT_MS: u64 = 2000;
pub const RETRY_AFTER_MS: u64 = 3000;

/// Ids minted by the guest have this bit set; the host's do not. (`Ids` hands out
/// 1..=0x7FFF on the host, 0x8000..=0xFFFF on the guest.)
pub const GUEST_ID_BIT: u16 = 0x8000;

/// Who first sent this id; it is the owner until a handover says otherwise.
pub fn minted_by(id: u16) -> Side {
    if id & GUEST_ID_BIT != 0 {
        Side::Guest
    } else {
        Side::Host
    }
}

/// Where both players are, as the side reading this sees them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub host: [f32; 3],
    pub guest: [f32; 3],
}

fn flat(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Whose zone the point is in. `now` is the current owner, if it has one (it keeps
/// the point out to [`OWN_EXIT_M`]; the other must come within [`OWN_ENTER_M`]).
/// The host wins where both claim. Where neither does, the current owner keeps it, else
/// the nearer player (host on a tie).
pub fn zone_owner(now: Option<Side>, pos: [f32; 3], view: &View) -> Side {
    let (dh, dg) = (flat(pos, view.host), flat(pos, view.guest));
    let host_claims = dh
        <= if now == Some(Side::Host) {
            OWN_EXIT_M
        } else {
            OWN_ENTER_M
        };
    let guest_claims = dg
        <= if now == Some(Side::Guest) {
            OWN_EXIT_M
        } else {
            OWN_ENTER_M
        };
    match (host_claims, guest_claims) {
        (true, _) => Side::Host,
        (false, true) => Side::Guest,
        (false, false) => now.unwrap_or(if dg < dh { Side::Guest } else { Side::Host }),
    }
}

/// What a handover message says. `epoch` rises by one with each handover of an id,
/// so a late message of an earlier one is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    /// The owner: I want to give you this one.
    Offer { id: u16, epoch: u16 },
    /// The taker: I have a copy of it; I will take it.
    Take { id: u16, epoch: u16 },
    /// The taker: I cannot (no copy, or it is not near me).
    Refuse { id: u16, epoch: u16 },
    /// The old owner: it is a copy here now; it is yours. Committed; always applied.
    Done { id: u16, epoch: u16 },
}

/// What the game side must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Out {
    /// Send this, reliably.
    Send(Msg),
    /// Stop sending this id and show it as a copy from its next entries.
    Release(u16),
    /// Start sending this id (from the copy that is shown).
    Acquire(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Settled,
    /// I own it and offered it.
    Offering {
        since_ms: u64,
    },
    /// It is not mine and I agreed to take it; waiting for `Done`.
    Taking,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    owner: Side,
    epoch: u16,
    phase: Phase,
    /// No new handover before this.
    quiet_until_ms: u64,
}

/// One side's table: only ids that were handed over (or are being) have a slot; the
/// rest belong to whoever minted them.
#[derive(Debug)]
pub struct Owners {
    me: Side,
    slots: HashMap<u16, Slot>,
}

impl Owners {
    pub fn new(me: Side) -> Self {
        Self {
            me,
            slots: HashMap::new(),
        }
    }

    pub fn me(&self) -> Side {
        self.me
    }

    pub fn owner(&self, id: u16) -> Side {
        self.slots
            .get(&id)
            .map_or_else(|| minted_by(id), |s| s.owner)
    }

    /// Whether this side sends `id` now. An id on offer is still sent until `Done`.
    pub fn is_mine(&self, id: u16) -> bool {
        self.owner(id) == self.me
    }

    pub fn in_handover(&self, id: u16) -> bool {
        self.slots
            .get(&id)
            .is_some_and(|s| s.phase != Phase::Settled)
    }

    pub fn handovers(&self) -> usize {
        self.slots
            .values()
            .filter(|s| s.phase != Phase::Settled)
            .count()
    }

    /// Forgets everything (connection lost, or the players moved apart and each keeps their own crowd).
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Forgets an id that is gone from the world.
    pub fn forget(&mut self, id: u16) {
        self.slots.remove(&id);
    }

    /// Looks at one entity this side owns, at `pos`. `pinned` is a side it must stay
    /// with (a player is in the car; a mission entity). Returns the offer to send when it
    /// should change hands.
    pub fn consider(
        &mut self,
        now_ms: u64,
        id: u16,
        pos: [f32; 3],
        pinned: Option<Side>,
        view: &View,
    ) -> Option<Out> {
        if !self.is_mine(id) || self.in_handover(id) {
            return None;
        }
        let slot = self.slots.get(&id).copied();
        if slot.is_some_and(|s| now_ms < s.quiet_until_ms) && pinned.is_none() {
            return None;
        }
        let want = pinned.unwrap_or_else(|| zone_owner(Some(self.me), pos, view));
        if want == self.me {
            return None;
        }
        let epoch = slot.map_or(0, |s| s.epoch).wrapping_add(1);
        self.slots.insert(
            id,
            Slot {
                owner: self.me,
                epoch,
                phase: Phase::Offering { since_ms: now_ms },
                quiet_until_ms: 0,
            },
        );
        Some(Out::Send(Msg::Offer { id, epoch }))
    }

    /// A message from the other side. `have_copy` is whether this side shows a copy
    /// of `id` now; `pos` is where it is (to check it is near this side).
    pub fn on_msg(
        &mut self,
        now_ms: u64,
        msg: Msg,
        have_copy: bool,
        pos: Option<[f32; 3]>,
        view: &View,
    ) -> Vec<Out> {
        let quiet = now_ms + DWELL_MS;
        match msg {
            Msg::Offer { id, epoch } => {
                let known = self.slots.get(&id).map_or(0, |s| s.epoch);
                if self.is_mine(id) || epoch.wrapping_sub(known) as i16 <= 0 {
                    return vec![]; // not the other's to offer, or an old one
                }
                // Accept at the looser radius: the owner decided from its own view.
                let near = pos.is_some_and(|p| zone_owner(Some(self.me), p, view) == self.me);
                if !have_copy || !near {
                    return vec![Out::Send(Msg::Refuse { id, epoch })];
                }
                self.slots.insert(
                    id,
                    Slot {
                        owner: self.me.other(),
                        epoch,
                        phase: Phase::Taking,
                        quiet_until_ms: quiet,
                    },
                );
                vec![Out::Send(Msg::Take { id, epoch })]
            }
            Msg::Take { id, epoch } => match self.slots.get_mut(&id) {
                Some(s) if s.epoch == epoch && matches!(s.phase, Phase::Offering { .. }) => {
                    *s = Slot {
                        owner: self.me.other(),
                        epoch,
                        phase: Phase::Settled,
                        quiet_until_ms: quiet,
                    };
                    vec![Out::Release(id), Out::Send(Msg::Done { id, epoch })]
                }
                _ => vec![],
            },
            Msg::Refuse { id, epoch } => {
                if let Some(s) = self.slots.get_mut(&id) {
                    if s.epoch == epoch && matches!(s.phase, Phase::Offering { .. }) {
                        s.phase = Phase::Settled;
                        s.quiet_until_ms = now_ms + RETRY_AFTER_MS;
                    }
                }
                vec![]
            }
            Msg::Done { id, epoch } => {
                let known = self.slots.get(&id).map_or(0, |s| s.epoch);
                if (epoch.wrapping_sub(known) as i16) < 0 {
                    return vec![];
                }
                self.slots.insert(
                    id,
                    Slot {
                        owner: self.me,
                        epoch,
                        phase: Phase::Settled,
                        quiet_until_ms: quiet,
                    },
                );
                vec![Out::Acquire(id)]
            }
        }
    }

    /// Drops offers nobody answered. A `Taking` is never dropped by time: the old owner
    /// has committed or will answer; only a lost connection ([`Owners::clear`]) ends it.
    pub fn tick(&mut self, now_ms: u64) {
        for s in self.slots.values_mut() {
            if let Phase::Offering { since_ms } = s.phase {
                if now_ms.saturating_sub(since_ms) >= OFFER_TIMEOUT_MS {
                    s.phase = Phase::Settled;
                    s.quiet_until_ms = now_ms + RETRY_AFTER_MS;
                }
            }
        }
    }

    /// Whether this side should hide one of its game's own people or cars at `pos`
    /// that has no id yet: it is in the other's zone.
    pub fn hides_native(&self, pos: [f32; 3], view: &View) -> bool {
        zone_owner(None, pos, view) != self.me
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: [f32; 3] = [0.0, 0.0, 0.0];

    fn view(guest_x: f32) -> View {
        View {
            host: HOST,
            guest: [guest_x, 0.0, 0.0],
        }
    }

    fn at(x: f32) -> [f32; 3] {
        [x, 0.0, 0.0]
    }

    #[test]
    fn the_host_owns_where_both_are_close() {
        let v = view(40.0);
        assert_eq!(zone_owner(None, at(20.0), &v), Side::Host);
        assert_eq!(zone_owner(Some(Side::Guest), at(20.0), &v), Side::Host);
        // Only the guest is near.
        assert_eq!(
            zone_owner(
                None,
                at(95.0),
                &View {
                    host: HOST,
                    guest: at(120.0)
                }
            ),
            Side::Guest
        );
    }

    #[test]
    fn far_from_both_the_nearer_owns_and_the_holder_keeps() {
        let v = view(300.0);
        assert_eq!(zone_owner(None, at(-150.0), &v), Side::Host);
        assert_eq!(zone_owner(None, at(450.0), &v), Side::Guest);
        assert_eq!(zone_owner(Some(Side::Guest), at(-150.0), &v), Side::Guest);
    }

    #[test]
    fn the_edge_has_a_margin() {
        let v = view(200.0);
        // 70 m from the host: not claimed by it afresh, kept if it already holds it.
        assert_eq!(zone_owner(Some(Side::Host), at(70.0), &v), Side::Host);
        assert_eq!(zone_owner(None, at(70.0), &v), Side::Host); // 130 m from the guest: nearer
        let v = view(120.0);
        assert_eq!(zone_owner(None, at(70.0), &v), Side::Guest); // 50 from the guest, 70 from the host
        assert_eq!(zone_owner(Some(Side::Host), at(70.0), &v), Side::Host);
        assert_eq!(zone_owner(Some(Side::Host), at(85.0), &v), Side::Guest);
    }

    #[test]
    fn ids_belong_to_who_minted_them() {
        assert_eq!(minted_by(5), Side::Host);
        assert_eq!(minted_by(GUEST_ID_BIT | 5), Side::Guest);
        let host = Owners::new(Side::Host);
        assert!(host.is_mine(5) && !host.is_mine(GUEST_ID_BIT | 5));
    }

    /// Runs one handover of `id` from the host to the guest; returns both tables.
    fn handover(id: u16, pos: [f32; 3], v: &View) -> (Owners, Owners) {
        let (mut h, mut g) = (Owners::new(Side::Host), Owners::new(Side::Guest));
        let Some(Out::Send(offer)) = h.consider(1000, id, pos, None, v) else {
            panic!("an offer")
        };
        assert!(
            h.is_mine(id) && h.in_handover(id),
            "still the host's until Done"
        );
        let out = g.on_msg(1010, offer, true, Some(pos), v);
        let [Out::Send(take)] = out[..] else {
            panic!("{out:?}")
        };
        assert!(
            !g.is_mine(id) && g.in_handover(id),
            "not the guest's until Done"
        );
        let out = h.on_msg(1020, take, true, Some(pos), v);
        assert_eq!(out[0], Out::Release(id));
        let Out::Send(done) = out[1] else { panic!() };
        assert!(!h.is_mine(id));
        assert_eq!(g.on_msg(1030, done, true, Some(pos), v), [Out::Acquire(id)]);
        (h, g)
    }

    #[test]
    fn a_handover_is_offer_take_done_and_the_tables_agree() {
        let v = view(150.0);
        let (h, g) = handover(7, at(120.0), &v);
        assert_eq!((h.owner(7), g.owner(7)), (Side::Guest, Side::Guest));
        assert!(g.is_mine(7) && !h.is_mine(7));
        assert_eq!((h.handovers(), g.handovers()), (0, 0));
        // Another id is untouched.
        assert!(h.is_mine(8) && !g.is_mine(8));
    }

    #[test]
    fn nothing_is_offered_while_it_belongs_there() {
        let v = view(150.0);
        let mut h = Owners::new(Side::Host);
        assert_eq!(h.consider(0, 7, at(30.0), None, &v), None);
        // Between the radii the host keeps it.
        assert_eq!(h.consider(0, 7, at(75.0), None, &v), None);
        // The guest's id is not the host's to offer.
        assert_eq!(h.consider(0, GUEST_ID_BIT | 1, at(30.0), None, &v), None);
    }

    #[test]
    fn it_is_not_handed_back_at_once() {
        let v = view(150.0);
        let (mut h, mut g) = handover(7, at(120.0), &v);
        // It walks back toward the host right away: the guest waits out the dwell.
        let near_host = at(10.0);
        assert_eq!(g.consider(1100, 7, near_host, None, &v), None);
        let Some(Out::Send(offer)) = g.consider(1030 + DWELL_MS, 7, near_host, None, &v) else {
            panic!("offer back")
        };
        assert_eq!(offer, Msg::Offer { id: 7, epoch: 2 });
        let out = h.on_msg(6100, offer, true, Some(near_host), &v);
        assert!(matches!(
            out[..],
            [Out::Send(Msg::Take { id: 7, epoch: 2 })]
        ));
    }

    #[test]
    fn a_refusal_or_silence_keeps_it_and_waits_before_asking_again() {
        let v = view(150.0);
        let (mut h, mut g) = (Owners::new(Side::Host), Owners::new(Side::Guest));
        let Some(Out::Send(offer)) = h.consider(0, 7, at(120.0), None, &v) else {
            panic!()
        };
        // The guest has no copy of it.
        let out = g.on_msg(5, offer, false, Some(at(120.0)), &v);
        let [Out::Send(refuse)] = out[..] else {
            panic!("{out:?}")
        };
        assert!(!g.in_handover(7));
        assert!(h.on_msg(10, refuse, true, None, &v).is_empty());
        assert!(h.is_mine(7) && !h.in_handover(7));
        assert_eq!(h.consider(500, 7, at(120.0), None, &v), None);
        assert!(
            h.consider(10 + RETRY_AFTER_MS, 7, at(120.0), None, &v)
                .is_some()
        );
        // No answer at all: the offer lapses.
        let mut h = Owners::new(Side::Host);
        h.consider(0, 7, at(120.0), None, &v);
        h.tick(OFFER_TIMEOUT_MS - 1);
        assert!(h.in_handover(7));
        h.tick(OFFER_TIMEOUT_MS);
        assert!(!h.in_handover(7) && h.is_mine(7));
    }

    #[test]
    fn the_taker_refuses_what_is_not_near_it() {
        let v = view(150.0);
        let mut g = Owners::new(Side::Guest);
        // At the host: the guest's own view says it is the host's.
        let out = g.on_msg(0, Msg::Offer { id: 7, epoch: 1 }, true, Some(at(10.0)), &v);
        assert!(matches!(out[..], [Out::Send(Msg::Refuse { .. })]));
        let out = g.on_msg(0, Msg::Offer { id: 7, epoch: 1 }, true, None, &v);
        assert!(matches!(out[..], [Out::Send(Msg::Refuse { .. })]));
    }

    #[test]
    fn a_car_with_a_player_in_it_stays_and_one_pinned_away_goes() {
        let v = view(150.0);
        let mut h = Owners::new(Side::Host);
        // The host's player drives it into the guest's zone: it stays the host's.
        assert_eq!(h.consider(0, 7, at(130.0), Some(Side::Host), &v), None);
        // The guest's player got in while it was the host's: offered at once, dwell or not.
        assert_eq!(
            h.consider(1, 7, at(10.0), Some(Side::Guest), &v),
            Some(Out::Send(Msg::Offer { id: 7, epoch: 1 }))
        );
        assert!(h.in_handover(7));
        // While offered it is not offered a second time.
        assert_eq!(h.consider(2, 7, at(10.0), Some(Side::Guest), &v), None);
    }

    #[test]
    fn old_and_stray_messages_do_nothing() {
        let v = view(150.0);
        let (mut h, mut g) = handover(7, at(120.0), &v);
        // A late Take or Offer of the finished handover.
        assert!(
            h.on_msg(2000, Msg::Take { id: 7, epoch: 1 }, true, None, &v)
                .is_empty()
        );
        assert!(
            g.on_msg(
                2000,
                Msg::Offer { id: 7, epoch: 1 },
                true,
                Some(at(120.0)),
                &v
            )
            .is_empty()
        );
        assert!(g.is_mine(7));
        // A Done older than the known epoch is ignored.
        assert!(
            g.on_msg(2000, Msg::Done { id: 7, epoch: 0 }, true, None, &v)
                .is_empty()
                || g.is_mine(7)
        );
        // A Take for an offer never made.
        assert!(
            h.on_msg(2000, Msg::Take { id: 9, epoch: 1 }, true, None, &v)
                .is_empty()
        );
    }

    #[test]
    fn a_taker_that_waits_still_gets_it_when_done_arrives_late() {
        let v = view(150.0);
        let (mut h, mut g) = (Owners::new(Side::Host), Owners::new(Side::Guest));
        let Some(Out::Send(offer)) = h.consider(0, 7, at(120.0), None, &v) else {
            panic!()
        };
        let _ = g.on_msg(1, offer, true, Some(at(120.0)), &v);
        g.tick(60_000);
        assert!(g.in_handover(7), "a Taking is not dropped by time");
        assert_eq!(
            g.on_msg(60_001, Msg::Done { id: 7, epoch: 1 }, true, None, &v),
            [Out::Acquire(7)]
        );
    }

    #[test]
    fn natives_in_the_other_zone_are_hidden() {
        let v = view(300.0);
        let (h, g) = (Owners::new(Side::Host), Owners::new(Side::Guest));
        assert!(!h.hides_native(at(10.0), &v) && g.hides_native(at(10.0), &v));
        assert!(h.hides_native(at(290.0), &v) && !g.hides_native(at(290.0), &v));
        // Where both are close the guest hides all of its own.
        let near = view(30.0);
        assert!(g.hides_native(at(15.0), &near) && !h.hides_native(at(15.0), &near));
    }

    #[test]
    fn clear_returns_every_id_to_its_minter() {
        let v = view(150.0);
        let (mut h, _) = handover(7, at(120.0), &v);
        assert!(!h.is_mine(7));
        h.clear();
        assert!(h.is_mine(7));
    }
}
