//! The host's crowd, shown to the guest.
//!
//! The game puts its crowd (people on foot, traffic) only around the player
//! (seen in the game: none around a ped 500 m away), so one world's crowd can
//! be shared only while the players are near each other. While they are, the
//! host is its owner: it looks at the peds and vehicles its game lists near its
//! player ([`SEND_EVERY_MS`]) and sends each as a self-contained entry; the
//! guest spawns none of its own, removes what its game had, and shows copies of
//! the host's, each smoothed like the other player. An entry not heard of for
//! [`UNSEEN_MS`] is gone. Farther apart than [`SHARE_UNTIL_M`], each keeps its
//! own crowd.
//!
//! This module is the bookkeeping (numbers, parts, what the guest has heard);
//! the game's side is in `game.rs`.

use std::collections::HashMap;
use std::hash::Hash;

use crate::proto::{CROWD_VEHICLE, Crowd, CrowdEntry, PlayerState};
use crate::smooth::{Buffer, Sample};

/// How often the host looks at its crowd and sends it.
pub const SEND_EVERY_MS: u64 = 100;
/// How far behind the newest update a crowd vehicle's copy is shown (milliseconds):
/// two sends and some, so it moves between updates it has, not on a guess.
pub const CAR_DELAY_MS: f64 = 220.0;
/// Copies are shown where the host has them now, not behind: run on from the newest
/// update by the time since the host read it (the clocks' offset holds the network's
/// delay), with its velocity and acceleration (see `smooth::Buffer::predicting`).
/// What they would be shown behind otherwise (kept for the debug and tests).
pub const DELAY_MS: f64 = 150.0;
/// Sharing starts when the players come this close, and ends past the second.
pub const SHARE_FROM_M: f32 = 80.0;
pub const SHARE_UNTIL_M: f32 = 120.0;
/// The spotlight: above this speed (m/s), what lies ahead of the player is made
/// first and what lies behind last.
pub const SPOT_FROM_MS: f32 = 3.0;
/// How near something counts as, by where it is from the way the player moves:
/// straight ahead, to the side, straight behind (times its real distance).
pub const SPOT_AHEAD: f32 = 0.5;
pub const SPOT_SIDE: f32 = 1.0;
pub const SPOT_BEHIND: f32 = 1.5;

/// How near `at` counts as from a player at `from` moving at `vel`: its distance,
/// shorter ahead and longer behind while the player moves (see [`SPOT_FROM_MS`]).
pub fn spot_m(from: [f32; 3], vel: [f32; 3], at: [f32; 3]) -> f32 {
    let d = [at[0] - from[0], at[1] - from[1], at[2] - from[2]];
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let speed = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
    let flat = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if speed < SPOT_FROM_MS || flat < 0.01 {
        return dist;
    }
    let cos = (d[0] * vel[0] + d[1] * vel[1]) / (flat * speed);
    let weight = if cos >= 0.0 {
        SPOT_SIDE + (SPOT_AHEAD - SPOT_SIDE) * cos
    } else {
        SPOT_SIDE + (SPOT_SIDE - SPOT_BEHIND) * cos
    };
    dist * weight
}

/// A parked vehicle (nobody at its wheel, standing) is sent again only this often
/// (under [`UNSEEN_MS`], so it is not taken for gone), or at once when it moves.
pub const PARKED_RESEND_MS: u64 = 1000;
/// Standing: slower than this (m/s). Moved: this far from where it was last sent (m).
pub const PARKED_STILL_MS: f32 = 0.1;
pub const PARKED_MOVED_M: f32 = 0.2;

/// Whether a vehicle with nobody at its wheel stands still.
pub fn parked(e: &CrowdEntry) -> bool {
    e.kind == CROWD_VEHICLE
        && e.driver == 0
        && e.vel.iter().map(|v| v * v).sum::<f32>().sqrt() < PARKED_STILL_MS
}

/// Whether entry `e` is sent this pass, given where and when it was last sent: every
/// pass unless parked; parked, when it moved or [`PARKED_RESEND_MS`] went by.
pub fn send_due(e: &CrowdEntry, last: Option<([f32; 3], u64)>, now_ms: u64) -> bool {
    let Some((at, sent)) = last else { return true };
    if !parked(e) {
        return true;
    }
    let moved = (0..3)
        .map(|i| (e.pos[i] - at[i]).powi(2))
        .sum::<f32>()
        .sqrt()
        > PARKED_MOVED_M;
    moved || now_ms.saturating_sub(sent) >= PARKED_RESEND_MS
}

/// The `max` nearest of `items` (each with its distance), nearest first.
pub fn nearest_of<K>(mut items: Vec<(K, f32)>, max: usize) -> Vec<K> {
    items.sort_by(|a, b| a.1.total_cmp(&b.1));
    items.truncate(max);
    items.into_iter().map(|(k, _)| k).collect()
}

/// An entry not in any update for this long is gone.
pub const UNSEEN_MS: u64 = 3000;
/// A number given up is not given again for this long (a late update of the
/// old one must not move a new one).
pub const ID_GRACE_MS: u64 = 5000;

/// Whether the crowd is shared, from whether it was and how far apart the players are.
pub fn sharing(was: bool, apart_m: f32) -> bool {
    if was {
        apart_m <= SHARE_UNTIL_M
    } else {
        apart_m <= SHARE_FROM_M
    }
}

/// The host's numbers for what it sends: one per entity while it is seen, never 0.
#[derive(Debug)]
pub struct Ids<K> {
    live: HashMap<K, u16>,
    /// Given up, and when.
    resting: Vec<(u16, u64)>,
    next: u16,
}

impl<K> Default for Ids<K> {
    fn default() -> Self {
        Self {
            live: HashMap::new(),
            resting: Vec::new(),
            next: 1,
        }
    }
}

impl<K: Hash + Eq + Copy> Ids<K> {
    /// The numbers for one look at the crowd, in its order (`None` when all are taken);
    /// the entities not in it give theirs up.
    pub fn look(&mut self, keys: &[K], now_ms: u64) -> Vec<Option<u16>> {
        let gone: Vec<K> = self
            .live
            .keys()
            .filter(|k| !keys.contains(k))
            .copied()
            .collect();
        for key in gone {
            if let Some(id) = self.live.remove(&key) {
                self.resting.push((id, now_ms));
            }
        }
        self.resting
            .retain(|&(_, since)| now_ms.saturating_sub(since) < ID_GRACE_MS);
        keys.iter().map(|&key| self.id(key)).collect()
    }

    fn id(&mut self, key: K) -> Option<u16> {
        if let Some(&id) = self.live.get(&key) {
            return Some(id);
        }
        for _ in 0..=u16::MAX {
            let id = self.next;
            // 1..=0x7FFF: the top bit says the guest minted it (owner::GUEST_ID_BIT).
            self.next = if self.next >= 0x7FFF {
                1
            } else {
                self.next + 1
            };
            let taken = id == 0
                || self.live.values().any(|&v| v == id)
                || self.resting.iter().any(|&(v, _)| v == id);
            if !taken {
                self.live.insert(key, id);
                return Some(id);
            }
        }
        None
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn len(&self) -> usize {
        self.live.len()
    }
}

/// One look at the crowd as datagram bodies: as many parts as it takes, the
/// last marked (an empty crowd is one empty part).
pub fn parts(entries: &[CrowdEntry], t_ms: u32, snapshot: u16) -> Vec<Crowd> {
    let mut out = vec![Crowd {
        t_ms,
        snapshot,
        ..Crowd::default()
    }];
    for &entry in entries {
        if out.last_mut().is_some_and(|c| c.push(entry).is_err()) {
            let mut next = Crowd {
                t_ms,
                snapshot,
                ..Crowd::default()
            };
            let _ = next.push(entry);
            out.push(next);
        }
    }
    if let Some(last) = out.last_mut() {
        last.last = true;
    }
    out
}

/// What the guest has heard of one entry.
#[derive(Debug, Clone)]
pub struct Heard {
    /// The newest entry.
    pub entry: CrowdEntry,
    pub buffer: Buffer,
    pub last_ms: u64,
}

impl Heard {
    pub fn is_vehicle(&self) -> bool {
        self.entry.kind == CROWD_VEHICLE
    }
}

/// The host's crowd as the guest has heard it.
#[derive(Debug, Default)]
pub struct Heards {
    pub by_id: HashMap<u16, Heard>,
}

/// How a crowd entry of `kind` is run on between its updates: the model the host sends by.
pub fn reckon_policy(kind: u8) -> crate::reckon::Policy {
    use crate::reckon::{Kind, Policy};
    Policy::of(if kind == crate::proto::CROWD_VEHICLE {
        Kind::CrowdCar
    } else {
        Kind::CrowdPed
    })
}

fn state_of(t_ms: u32, e: &CrowdEntry) -> PlayerState {
    PlayerState {
        t_ms,
        pos: e.pos,
        vel: e.vel,
        heading: e.heading,
        model: e.model,
        move_state: e.move_state,
        flags: 0,
        health: 0,
    }
}

impl Heards {
    /// A part that arrived at `now_ms`. An id whose kind or model changed is
    /// another entity: heard anew.
    pub fn take(&mut self, now_ms: u64, crowd: &Crowd) {
        for e in crowd.entries() {
            let buffer = || {
                if e.kind == CROWD_VEHICLE {
                    Buffer::with_delay(CAR_DELAY_MS)
                } else {
                    Buffer::reckoning(reckon_policy(e.kind))
                }
            };
            let fresh = || Heard {
                entry: *e,
                buffer: buffer(),
                last_ms: now_ms,
            };
            let heard = self.by_id.entry(e.id).or_insert_with(fresh);
            if heard.entry.kind != e.kind || heard.entry.model != e.model {
                *heard = fresh();
            }
            heard.entry = *e;
            heard.last_ms = now_ms;
            heard
                .buffer
                .push_tilted(now_ms, state_of(crowd.t_ms, e), [e.pitch, e.roll]);
        }
    }

    /// Forgets what has not been heard of for [`UNSEEN_MS`]: the ids.
    pub fn expire(&mut self, now_ms: u64) -> Vec<u16> {
        let gone: Vec<u16> = self
            .by_id
            .iter()
            .filter(|(_, h)| now_ms.saturating_sub(h.last_ms) > UNSEEN_MS)
            .map(|(&id, _)| id)
            .collect();
        for id in &gone {
            self.by_id.remove(id);
        }
        gone
    }

    pub fn sample(&self, id: u16, now_ms: u64) -> Option<Sample> {
        self.by_id.get(&id)?.buffer.sample(now_ms)
    }

    /// The ids nearest `from` first.
    pub fn nearest(&self, from: [f32; 3]) -> Vec<u16> {
        self.spotlit(from, [0.0; 3])
    }

    /// The ids nearest first, by [`spot_m`]: for a player moving at `vel`, those
    /// ahead before those beside and behind.
    pub fn spotlit(&self, from: [f32; 3], vel: [f32; 3]) -> Vec<u16> {
        let mut ids: Vec<(f32, u16)> = self
            .by_id
            .iter()
            .map(|(&id, h)| (spot_m(from, vel, h.entry.pos), id))
            .collect();
        ids.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        ids.into_iter().map(|(_, id)| id).collect()
    }

    pub fn clear(&mut self) {
        self.by_id.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_nearest_are_kept() {
        let items = vec![("far", 80.0), ("near", 5.0), ("mid", 40.0)];
        assert_eq!(nearest_of(items.clone(), 2), vec!["near", "mid"]);
        assert_eq!(nearest_of(items, 9), vec!["near", "mid", "far"]);
    }

    #[test]
    fn parked_cars_are_sent_now_and_then_moving_ones_every_pass() {
        let car = CrowdEntry {
            kind: CROWD_VEHICLE,
            model: 1,
            pos: [10.0, 0.0, 0.0],
            ..CrowdEntry::default()
        };
        // Never sent: now.
        assert!(send_due(&car, None, 5000));
        // Parked, sent 500 ms ago where it stands: not yet; 1000 ms ago: again.
        assert!(!send_due(&car, Some((car.pos, 4500)), 5000));
        assert!(send_due(&car, Some((car.pos, 4000)), 5000));
        // Pushed half a metre: at once.
        assert!(send_due(&car, Some(([10.5, 0.0, 0.0], 4900)), 5000));
        // Someone at its wheel, or moving: every pass.
        assert!(send_due(
            &CrowdEntry { driver: 7, ..car },
            Some((car.pos, 4900)),
            5000
        ));
        assert!(send_due(
            &CrowdEntry {
                vel: [3.0, 0.0, 0.0],
                ..car
            },
            Some((car.pos, 4900)),
            5000
        ));
        // Peds are not held back here.
        assert!(send_due(
            &CrowdEntry {
                kind: crate::proto::CROWD_PED,
                ..car
            },
            Some((car.pos, 4900)),
            5000
        ));
    }

    #[test]
    fn the_spotlight_puts_what_is_ahead_first() {
        let at = [0.0; 3];
        let north = [0.0, 20.0, 0.0];
        // Standing: plain distance.
        assert!((spot_m(at, [0.0; 3], [0.0, -30.0, 0.0]) - 30.0).abs() < 1e-4);
        // Driving north: 30 m ahead counts as 15, beside as 30, behind as 45.
        assert!((spot_m(at, north, [0.0, 30.0, 0.0]) - 15.0).abs() < 1e-4);
        assert!((spot_m(at, north, [30.0, 0.0, 0.0]) - 30.0).abs() < 1e-4);
        assert!((spot_m(at, north, [0.0, -30.0, 0.0]) - 45.0).abs() < 1e-4);
        // So a car 50 m ahead comes before one 30 m behind.
        assert!(spot_m(at, north, [0.0, 50.0, 0.0]) < spot_m(at, north, [0.0, -30.0, 0.0]));
        // Too slow to count as moving.
        assert!((spot_m(at, [0.0, 2.0, 0.0], [0.0, -30.0, 0.0]) - 30.0).abs() < 1e-4);
    }
    use crate::proto::{CROWD_ENTRIES, CROWD_PED};

    fn entry(id: u16, x: f32) -> CrowdEntry {
        CrowdEntry {
            id,
            kind: CROWD_PED,
            model: 9,
            pos: [x, 0.0, 0.0],
            vel: [1.0, 0.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn sharing_has_a_margin() {
        assert!(!sharing(false, 100.0));
        assert!(sharing(false, 50.0));
        assert!(sharing(true, 100.0));
        assert!(!sharing(true, 130.0));
    }

    #[test]
    fn ids_stay_while_seen_and_rest_before_coming_back() {
        let mut ids = Ids::default();
        let first = ids.look(&['a', 'b'], 0);
        assert_eq!(first, [Some(1), Some(2)]);
        assert_eq!(ids.look(&['b', 'a', 'c'], 100), [Some(2), Some(1), Some(3)]);
        // a is gone; its number is not given to d, nor after the counter wraps.
        assert_eq!(ids.look(&['b', 'c', 'd'], 200), [Some(2), Some(3), Some(4)]);
        ids.next = u16::MAX;
        assert_eq!(
            ids.look(&['b', 'c', 'd', 'e', 'f'], 300),
            [Some(2), Some(3), Some(4), Some(u16::MAX), Some(5)]
        );
        // After the grace it may be given again.
        ids.next = 1;
        assert_eq!(ids.look(&['g'], 300 + ID_GRACE_MS)[0], Some(1));
        assert_eq!(ids.len(), 1);
    }

    #[test]
    fn a_look_is_split_into_parts_with_the_last_marked() {
        let entries: Vec<CrowdEntry> = (1..=50).map(|i| entry(i, f32::from(i))).collect();
        let parts = parts(&entries, 7, 3);
        assert_eq!(
            parts.iter().map(|p| p.count as usize).collect::<Vec<_>>(),
            [CROWD_ENTRIES, CROWD_ENTRIES, 2]
        );
        assert_eq!(
            parts.iter().map(|p| p.last).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert!(parts.iter().all(|p| p.t_ms == 7 && p.snapshot == 3));
        let empty = super::parts(&[], 1, 1);
        assert_eq!((empty.len(), empty[0].count, empty[0].last), (1, 0, true));
    }

    #[test]
    fn the_guest_hears_moves_and_forgets() {
        let mut heards = Heards::default();
        for (t, now) in [(0u32, 1000u64), (100, 1100), (200, 1200)] {
            let mut crowd = Crowd {
                t_ms: t,
                ..Crowd::default()
            };
            crowd.push(entry(5, t as f32 / 100.0)).expect("room");
            crowd.push(entry(6, 50.0)).expect("room");
            heards.take(now, &crowd);
        }
        assert_eq!(heards.nearest([0.0; 3]), [5, 6]);
        // Shown where the host has it now, once the last correction is eased in:
        // BLEND_MS past its newest (2.0, at 1 m/s).
        let s = heards
            .sample(5, 1200 + crate::smooth::BLEND_MS)
            .expect("a sample");
        assert!((s.pos[0] - 2.25).abs() < 1e-3, "{:?}", s.pos);
        // Another model under the same number is another entity.
        let mut crowd = Crowd {
            t_ms: 300,
            ..Crowd::default()
        };
        crowd
            .push(CrowdEntry {
                model: 10,
                ..entry(6, 50.0)
            })
            .expect("room");
        heards.take(1300, &crowd);
        assert_eq!(heards.by_id[&6].buffer.len(), 1);
        assert!(heards.expire(1200 + UNSEEN_MS).is_empty());
        assert_eq!(heards.expire(1201 + UNSEEN_MS), [5]);
        assert_eq!(heards.by_id.len(), 1);
    }
}
