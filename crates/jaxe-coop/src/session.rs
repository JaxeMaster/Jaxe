//! The connection between two players, as a state machine with no socket and
//! no clock of its own: datagrams and the time go in, datagrams and events
//! come out.
//!
//! One player hosts and waits; the other (the guest) sends `HELLO` once a
//! second until the host answers `WELCOME` with a session id. From then on
//! both send `PLAYER` 20 times a second and `PING` once a second, and the host
//! sends `WORLD` once a second. Nothing is resent: every `PLAYER` and `WORLD`
//! is whole, so a lost one is replaced by the next. Five seconds without a
//! datagram ends the connection; the guest then says `HELLO` again.

use std::net::SocketAddr;

use crate::proto::{
    Acks, Body, Crowd, CrowdOutfit, Hello, KINDS, Look, Outfit, Packet, PlayerState, REFUSE_BUILD,
    REFUSE_BUSY, VehicleState, WorldState, newer,
};
use crate::reckon;
use crate::reliable::{Incoming, Outgoing};

pub const PLAYER_INTERVAL_MS: u64 = 33;
pub const WORLD_INTERVAL_MS: u64 = 1000;
/// What a player wears is said again this often (it is small and rarely changes).
pub const OUTFIT_INTERVAL_MS: u64 = 2000;
pub const PING_INTERVAL_MS: u64 = 1000;
pub const HELLO_INTERVAL_MS: u64 = 1000;
pub const TIMEOUT_MS: u64 = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Guest,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected {
        name: String,
        session: u32,
    },
    Disconnected {
        why: &'static str,
    },
    Refused {
        reason: u8,
    },
    Player(PlayerState),
    World(WorldState),
    Outfit(Outfit),
    Vehicle(VehicleState),
    /// A part of the host's crowd (guest only).
    Crowd(Box<Crowd>),
    /// A vehicle's look (the other player's vehicle, or one of the host's crowd).
    Look(Box<Look>),
    CrowdOutfit(Box<CrowdOutfit>),
    Report(Box<crate::report::Report>),
    /// A happening of the other side's (a shot, a hit, a ragdoll, getting in or out),
    /// heard for the first time.
    Happened(crate::events::Event),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub sent: u64,
    pub received: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// Datagrams that did not decode.
    pub malformed: u64,
    /// Datagrams from another address or another session.
    pub foreign: u64,
    /// `PLAYER` updates older than one already had.
    pub stale: u64,
    /// Datagrams that never came (gaps in the sequence numbers).
    pub lost: u64,
    /// Datagrams that came after a newer one (out of order).
    pub late: u64,
    /// Datagrams and bytes by type ([`crate::proto::kind_name`]).
    pub sent_by: [u32; KINDS],
    pub received_by: [u32; KINDS],
    pub bytes_sent_by: [u32; KINDS],
    /// Things sent until heard: waiting now, sent again, heard by the other side, given up.
    pub reliable_waiting: u32,
    pub reliable_resent: u64,
    pub reliable_acked: u64,
    pub reliable_gave_up: u64,
}

impl Stats {
    /// The counts by type as text, the types with none left out: "player 120/118, crowd 40/0 (46 kB)"
    /// is sent/received, and the bytes sent where they are many.
    pub fn by_type(&self) -> String {
        let parts: Vec<String> = (0..KINDS)
            .filter(|&k| self.sent_by[k] != 0 || self.received_by[k] != 0)
            .map(|k| {
                let bytes = self.bytes_sent_by[k];
                let size = if bytes >= 10_000 {
                    format!(" ({} kB)", bytes / 1000)
                } else {
                    String::new()
                };
                format!(
                    "{} {}/{}{size}",
                    crate::proto::kind_name(k),
                    self.sent_by[k],
                    self.received_by[k]
                )
            })
            .collect();
        parts.join(", ")
    }
}

pub struct Session {
    role: Role,
    hello: Hello,
    /// Guest: the host's address. Host: the guest's, while one is connected.
    peer: Option<SocketAddr>,
    connected: bool,
    session: u32,
    next_session: u32,
    tx_seq: u32,
    last_player_seq: Option<u32>,
    /// The newest sequence number of any datagram of the session.
    last_seq: Option<u32>,
    last_rx_ms: u64,
    last_hello_ms: Option<u64>,
    last_player_ms: Option<u64>,
    last_world_ms: Option<u64>,
    last_outfit_ms: Option<u64>,
    last_vehicle_ms: Option<u64>,
    /// The time stamps of the player and vehicle states last sent.
    sent_player_t: Option<u32>,
    sent_vehicle_t: Option<u32>,
    /// Send the player and vehicle by dead reckoning: only when the other end's guess from
    /// what it was last sent would be wrong (set by the owner after `new`).
    pub reckon: bool,
    player_track: reckon::Track,
    vehicle_track: reckon::Track,
    sent_player: Option<PlayerState>,
    sent_vehicle: Option<VehicleState>,
    /// Player and vehicle states read and not sent (dead reckoning held them back).
    pub held: [u64; 2],
    /// The vehicle this player is in, to send (set by the owner before `poll`).
    pub vehicle: Option<VehicleState>,
    /// What this player wears, to send (set by the owner before `poll`).
    pub outfit: Option<Outfit>,
    /// Parts of the host's crowd to send (host only; set by the owner before `poll`, sent by it).
    pub crowd: Vec<Crowd>,
    /// Vehicle looks to send (set by the owner before `poll`, sent by it).
    pub looks: Vec<Look>,
    /// What the host's crowd wears, to send (set by the host before `poll`).
    pub crowd_outfits: Vec<CrowdOutfit>,
    /// Happenings to send until heard (their numbers are given here).
    pub happenings: Vec<crate::events::Event>,
    happening_key: u32,
    /// What this game measured of itself, to send (each once).
    pub report: Option<crate::report::Report>,
    sent_report_t: Option<u32>,
    /// Looks and outfits are sent until heard.
    rel_out: Outgoing<Body>,
    rel_in: Incoming,
    last_ping_ms: Option<u64>,
    pub rtt_ms: Option<u32>,
    pub stats: Stats,
}

/// Datagrams to send.
pub type Outbox = Vec<(SocketAddr, Vec<u8>)>;

fn due(last: Option<u64>, now_ms: u64, every: u64) -> bool {
    last.is_none_or(|at| now_ms.saturating_sub(at) >= every)
}

/// As [`due`], and notes the send: on the beat of `every` where it has been kept, so that
/// being asked a few ms late each time does not make the rate lower than asked.
fn paced(last: &mut Option<u64>, now_ms: u64, every: u64) -> bool {
    match *last {
        Some(at) if now_ms.saturating_sub(at) < every => false,
        Some(at) if now_ms.saturating_sub(at) < 2 * every => {
            *last = Some(at + every);
            true
        }
        _ => {
            *last = Some(now_ms);
            true
        }
    }
}

impl Session {
    /// `host` is the address a guest connects to (`None` for the host).
    /// `seed` starts the host's session ids.
    /// Whether this read of the player goes out: always without dead reckoning; with it,
    /// when the other end's guess would be off, or anything it cannot guess changed.
    fn player_due(&mut self, state: &PlayerState) -> bool {
        if !self.reckon {
            return true;
        }
        let kin = kin(state, state.move_state);
        let changed = self.sent_player.is_none_or(|p| {
            p.model != state.model || p.flags != state.flags || p.health != state.health
        });
        let policy = reckon::Policy::of(reckon::Kind::Walker);
        if changed || reckon::decide(&policy, &self.player_track, &kin).is_some() {
            self.player_track.accept(kin);
            self.sent_player = Some(*state);
            return true;
        }
        false
    }

    /// As [`Session::player_due`] for the vehicle: its seat, and the controls it is driven
    /// with (the other end drives its copy with them), are sent as they change.
    fn vehicle_due(&mut self, vehicle: &VehicleState) -> bool {
        if !self.reckon {
            return true;
        }
        let kin = kin(&vehicle.state, vehicle.seat as u8);
        let near = |a: f32, b: f32| (a - b).abs() < 0.1;
        let changed = self.sent_vehicle.is_none_or(|v| {
            v.state.model != vehicle.state.model
                || v.state.health != vehicle.state.health
                || !near(v.steer, vehicle.steer)
                || match (v.input, vehicle.input) {
                    (Some(a), Some(b)) => {
                        !(near(a.throttle, b.throttle)
                            && near(a.brake, b.brake)
                            && near(a.steer, b.steer)
                            && near(a.handbrake, b.handbrake))
                    }
                    (a, b) => a.is_some() != b.is_some(),
                }
        });
        let policy = reckon::Policy::of(reckon::Kind::Car);
        if changed || reckon::decide(&policy, &self.vehicle_track, &kin).is_some() {
            self.vehicle_track.accept(kin);
            self.sent_vehicle = Some(*vehicle);
            return true;
        }
        false
    }

    pub fn new(role: Role, host: Option<SocketAddr>, hello: Hello, seed: u32) -> Self {
        Self {
            role,
            hello,
            peer: if role == Role::Guest { host } else { None },
            connected: false,
            session: 0,
            next_session: seed | 1,
            tx_seq: 0,
            last_player_seq: None,
            last_seq: None,
            last_rx_ms: 0,
            last_hello_ms: None,
            last_player_ms: None,
            last_world_ms: None,
            last_outfit_ms: None,
            last_vehicle_ms: None,
            sent_player_t: None,
            sent_vehicle_t: None,
            reckon: false,
            player_track: reckon::Track::default(),
            vehicle_track: reckon::Track::default(),
            sent_player: None,
            sent_vehicle: None,
            held: [0; 2],
            vehicle: None,
            outfit: None,
            crowd: Vec::new(),
            looks: Vec::new(),
            crowd_outfits: Vec::new(),
            happenings: Vec::new(),
            happening_key: 0,
            report: None,
            sent_report_t: None,
            rel_out: Outgoing::default(),
            rel_in: Incoming::default(),
            last_ping_ms: None,
            rtt_ms: None,
            stats: Stats::default(),
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn peer(&self) -> Option<SocketAddr> {
        self.peer
    }

    fn send(&mut self, to: SocketAddr, body: Body, out: &mut Outbox) {
        self.tx_seq = self.tx_seq.wrapping_add(1);
        let bytes = Packet {
            session: self.session,
            seq: self.tx_seq,
            body,
        }
        .encode();
        self.stats.sent += 1;
        self.stats.bytes_sent += bytes.len() as u64;
        let kind = crate::proto::kind_of(&bytes);
        self.stats.sent_by[kind] = self.stats.sent_by[kind].wrapping_add(1);
        self.stats.bytes_sent_by[kind] =
            self.stats.bytes_sent_by[kind].wrapping_add(bytes.len() as u32);
        out.push((to, bytes));
    }

    fn drop_connection(&mut self, why: &'static str, events: &mut Vec<Event>) {
        if !self.connected {
            return;
        }
        self.connected = false;
        self.session = 0;
        self.last_player_seq = None;
        self.last_seq = None;
        self.rtt_ms = None;
        self.last_hello_ms = None;
        if self.role == Role::Host {
            self.peer = None;
        }
        events.push(Event::Disconnected { why });
    }

    fn connect(
        &mut self,
        now_ms: u64,
        from: SocketAddr,
        name: String,
        session: u32,
        events: &mut Vec<Event>,
    ) {
        self.peer = Some(from);
        self.connected = true;
        self.session = session;
        self.last_player_seq = None;
        self.last_seq = None;
        self.last_rx_ms = now_ms;
        self.last_player_ms = None;
        self.last_world_ms = None;
        self.last_outfit_ms = None;
        self.last_vehicle_ms = None;
        self.sent_player_t = None;
        self.sent_vehicle_t = None;
        self.player_track = reckon::Track::default();
        self.vehicle_track = reckon::Track::default();
        self.sent_player = None;
        self.sent_vehicle = None;
        self.last_ping_ms = None;
        self.rel_out.clear();
        self.rel_in.clear();
        self.sent_report_t = None;
        events.push(Event::Connected { name, session });
    }

    /// A datagram that arrived from `from` at `now_ms`.
    pub fn on_datagram(
        &mut self,
        now_ms: u64,
        from: SocketAddr,
        data: &[u8],
        out: &mut Outbox,
        events: &mut Vec<Event>,
    ) {
        self.stats.received += 1;
        self.stats.bytes_received += data.len() as u64;
        let kind = crate::proto::kind_of(data);
        self.stats.received_by[kind] = self.stats.received_by[kind].wrapping_add(1);
        let Ok(packet) = Packet::decode(data) else {
            self.stats.malformed += 1;
            return;
        };
        match packet.body {
            Body::Hello(hello) => self.on_hello(now_ms, from, hello, out, events),
            Body::Welcome(hello) => {
                if self.role == Role::Guest
                    && !self.connected
                    && self.peer == Some(from)
                    && packet.session != 0
                {
                    if hello.build == self.hello.build {
                        self.connect(now_ms, from, hello.name(), packet.session, events);
                    } else {
                        events.push(Event::Refused {
                            reason: REFUSE_BUILD,
                        });
                    }
                }
            }
            Body::Refuse { reason } => {
                if self.role == Role::Guest && !self.connected && self.peer == Some(from) {
                    events.push(Event::Refused { reason });
                }
            }
            body => {
                if !self.connected || self.peer != Some(from) || packet.session != self.session {
                    self.stats.foreign += 1;
                    return;
                }
                self.last_rx_ms = now_ms;
                if self.last_seq.is_none_or(|last| newer(packet.seq, last)) {
                    self.note_gap(self.last_seq, packet.seq);
                    self.last_seq = Some(packet.seq);
                } else {
                    // Counted as lost when the newer one came: it was only late.
                    self.stats.lost = self.stats.lost.saturating_sub(1);
                    self.stats.late += 1;
                }
                match body {
                    Body::Player(state) => {
                        if let Some(last) = self.last_player_seq
                            && !newer(packet.seq, last)
                        {
                            self.stats.stale += 1;
                            return;
                        }
                        self.last_player_seq = Some(packet.seq);
                        events.push(Event::Player(state));
                    }
                    Body::World(world) => {
                        if self.role == Role::Guest {
                            events.push(Event::World(world));
                        }
                    }
                    Body::Outfit(outfit) => events.push(Event::Outfit(outfit)),
                    Body::Vehicle(vehicle) => events.push(Event::Vehicle(vehicle)),
                    Body::Look(look) => {
                        if look.rid == 0 || self.rel_in.take(look.rid) {
                            events.push(Event::Look(Box::new(look)));
                        }
                    }
                    Body::CrowdOutfit(o) => {
                        if o.rid == 0 || self.rel_in.take(o.rid) {
                            events.push(Event::CrowdOutfit(Box::new(o)));
                        }
                    }
                    Body::Event(e) => {
                        if self.rel_in.take(e.id) {
                            events.push(Event::Happened(e));
                        }
                    }
                    Body::Ack(acks) => self.rel_out.ack(acks.numbers()),
                    Body::Report(report) => events.push(Event::Report(Box::new(report))),
                    // From the host; from the guest only with crowd ownership on (its zone's).
                    Body::Crowd(crowd) => events.push(Event::Crowd(Box::new(crowd))),
                    Body::Ping { t_ms } => self.send(from, Body::Pong { t_ms }, out),
                    Body::Pong { t_ms } => self.rtt_ms = Some((now_ms as u32).wrapping_sub(t_ms)),
                    Body::Bye { .. } => self.drop_connection("the other player left", events),
                    _ => {}
                }
            }
        }
    }

    fn on_hello(
        &mut self,
        now_ms: u64,
        from: SocketAddr,
        hello: Hello,
        out: &mut Outbox,
        events: &mut Vec<Event>,
    ) {
        if self.role != Role::Host {
            return;
        }
        if hello.build != self.hello.build {
            self.send(
                from,
                Body::Refuse {
                    reason: REFUSE_BUILD,
                },
                out,
            );
            return;
        }
        if self.connected && self.peer != Some(from) {
            self.send(
                from,
                Body::Refuse {
                    reason: REFUSE_BUSY,
                },
                out,
            );
            return;
        }
        if self.connected {
            // Our WELCOME was lost, or the guest's game started again: the
            // same session goes on, with its sequence numbers counted anew.
            self.last_player_seq = None;
            self.last_seq = None;
            self.last_rx_ms = now_ms;
        } else {
            let session = self.next_session;
            self.next_session = self
                .next_session
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223)
                | 1;
            self.connect(now_ms, from, hello.name(), session, events);
        }
        self.send(from, Body::Welcome(self.hello), out);
    }

    /// What is due at `now_ms`. `local` is this player's own state, `world`
    /// the host's clock and weather; either may be missing (not in the world
    /// yet).
    pub fn poll(
        &mut self,
        now_ms: u64,
        local: Option<&PlayerState>,
        world: Option<&WorldState>,
        out: &mut Outbox,
        events: &mut Vec<Event>,
    ) {
        if self.connected && now_ms.saturating_sub(self.last_rx_ms) >= TIMEOUT_MS {
            self.drop_connection("nothing heard for 5 s", events);
        }
        let crowd = std::mem::take(&mut self.crowd);
        let looks = std::mem::take(&mut self.looks);
        let crowd_outfits = std::mem::take(&mut self.crowd_outfits);
        let happenings = std::mem::take(&mut self.happenings);
        let Some(peer) = self.peer else { return };
        if !self.connected {
            if self.role == Role::Guest && due(self.last_hello_ms, now_ms, HELLO_INTERVAL_MS) {
                self.last_hello_ms = Some(now_ms);
                self.send(peer, Body::Hello(self.hello), out);
            }
            return;
        }
        // The player's and the vehicle's state only as the game reads them anew: one sent
        // again says nothing (the game's frames can be fewer than the sends).
        if let Some(state) = local
            && self.sent_player_t != Some(state.t_ms)
            && paced(&mut self.last_player_ms, now_ms, PLAYER_INTERVAL_MS)
        {
            self.sent_player_t = Some(state.t_ms);
            if self.player_due(state) {
                self.send(peer, Body::Player(*state), out);
            } else {
                self.held[0] += 1;
            }
        }
        if let (Role::Host, Some(world)) = (self.role, world)
            && due(self.last_world_ms, now_ms, WORLD_INTERVAL_MS)
        {
            self.last_world_ms = Some(now_ms);
            self.send(peer, Body::World(*world), out);
        }
        if let Some(vehicle) = self.vehicle
            && self.sent_vehicle_t != Some(vehicle.state.t_ms)
            && paced(&mut self.last_vehicle_ms, now_ms, PLAYER_INTERVAL_MS)
        {
            self.sent_vehicle_t = Some(vehicle.state.t_ms);
            if self.vehicle_due(&vehicle) {
                self.send(peer, Body::Vehicle(vehicle), out);
            } else {
                self.held[1] += 1;
            }
        }
        for part in crowd {
            self.send(peer, Body::Crowd(part), out);
        }
        if let Some(report) = self.report
            && self.sent_report_t != Some(report.t_ms)
        {
            self.sent_report_t = Some(report.t_ms);
            self.send(peer, Body::Report(report), out);
        }
        // Sent until heard: each with its number, those not yet acknowledged again.
        for o in crowd_outfits {
            let body = self.rel_out.push(2 << 32 | u64::from(o.id), now_ms, |rid| {
                Body::CrowdOutfit(CrowdOutfit { rid, ..o })
            });
            self.send(peer, body, out);
        }
        for look in looks {
            let key = 1 << 32 | u64::from(look.kind) << 16 | u64::from(look.id);
            let body = self
                .rel_out
                .push(key, now_ms, |rid| Body::Look(Look { rid, ..look }));
            self.send(peer, body, out);
        }
        // Each happening its own key: none replaces another still waiting.
        for e in happenings {
            self.happening_key = self.happening_key.wrapping_add(1);
            let body = self
                .rel_out
                .push(3 << 32 | u64::from(self.happening_key), now_ms, |id| {
                    Body::Event(crate::events::Event { id, ..e })
                });
            self.send(peer, body, out);
        }
        for (_, body) in self.rel_out.due(now_ms, self.rtt_ms) {
            self.send(peer, body, out);
        }
        loop {
            let acks = self.rel_in.acks();
            if acks.is_empty() {
                break;
            }
            self.send(peer, Body::Ack(Acks::new(&acks)), out);
        }
        self.stats.reliable_waiting = self.rel_out.waiting() as u32;
        self.stats.reliable_resent = self.rel_out.resent;
        self.stats.reliable_acked = self.rel_out.acked;
        self.stats.reliable_gave_up = self.rel_out.gave_up;
        if let Some(outfit) = self.outfit
            && due(self.last_outfit_ms, now_ms, OUTFIT_INTERVAL_MS)
        {
            self.last_outfit_ms = Some(now_ms);
            self.send(peer, Body::Outfit(outfit), out);
        }
        if due(self.last_ping_ms, now_ms, PING_INTERVAL_MS) {
            self.last_ping_ms = Some(now_ms);
            self.send(
                peer,
                Body::Ping {
                    t_ms: now_ms as u32,
                },
                out,
            );
        }
    }

    /// The datagram that tells the other player we are leaving.
    pub fn bye(&mut self, out: &mut Outbox) {
        if let (true, Some(peer)) = (self.connected, self.peer) {
            self.send(peer, Body::Bye { reason: 0 }, out);
        }
    }

    /// Counts datagrams that never came, from the gap before `seq`.
    fn note_gap(&mut self, previous: Option<u32>, seq: u32) {
        if let Some(previous) = previous {
            let gap = seq.wrapping_sub(previous);
            if (2..1000).contains(&gap) {
                self.stats.lost += u64::from(gap - 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Crowd;

    const BUILD: u64 = 0xb99f_876b_74d4_a77f;

    fn addr(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    struct Pair {
        host: Session,
        guest: Session,
        host_events: Vec<Event>,
        guest_events: Vec<Event>,
        /// Datagrams carried so far, for a rule that loses some.
        carried: u64,
    }

    const HOST: u16 = 7790;
    const GUEST: u16 = 50_000;

    impl Pair {
        fn new() -> Self {
            Self {
                host: Session::new(Role::Host, None, Hello::new(BUILD, "host"), 7),
                guest: Session::new(Role::Guest, Some(addr(HOST)), Hello::new(BUILD, "guest"), 0),
                host_events: Vec::new(),
                guest_events: Vec::new(),
                carried: 0,
            }
        }

        /// One step at `now`: both sides send what is due, and every datagram
        /// `keep` lets through is delivered (answers too).
        fn step(&mut self, now: u64, keep: &dyn Fn(u64) -> bool) {
            let local = PlayerState {
                t_ms: now as u32,
                pos: [now as f32, 0.0, 0.0],
                ..Default::default()
            };
            let world = WorldState {
                hour: 12,
                ..Default::default()
            };
            let (mut to_guest, mut to_host) = (Outbox::new(), Outbox::new());
            self.host.poll(
                now,
                Some(&local),
                Some(&world),
                &mut to_guest,
                &mut self.host_events,
            );
            self.guest.poll(
                now,
                Some(&local),
                None,
                &mut to_host,
                &mut self.guest_events,
            );
            while !to_guest.is_empty() || !to_host.is_empty() {
                for (_, data) in std::mem::take(&mut to_guest) {
                    self.carried += 1;
                    if keep(self.carried) {
                        self.guest.on_datagram(
                            now,
                            addr(HOST),
                            &data,
                            &mut to_host,
                            &mut self.guest_events,
                        );
                    }
                }
                for (_, data) in std::mem::take(&mut to_host) {
                    self.carried += 1;
                    if keep(self.carried) {
                        self.host.on_datagram(
                            now,
                            addr(GUEST),
                            &data,
                            &mut to_guest,
                            &mut self.host_events,
                        );
                    }
                }
            }
        }

        fn run(&mut self, from: u64, to: u64, keep: &dyn Fn(u64) -> bool) {
            for now in (from..to).step_by(10) {
                self.step(now, keep);
            }
        }
    }

    fn players(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, Event::Player(_)))
            .count()
    }

    #[test]
    fn each_side_sends_the_crowd_it_is_given() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        let part = Crowd {
            t_ms: 1,
            count: 0,
            last: true,
            ..Crowd::default()
        };
        pair.host.crowd = vec![part, part];
        pair.guest.crowd = vec![part];
        pair.run(500, 520, &|_| true);
        let crowds = |events: &[Event]| {
            events
                .iter()
                .filter(|e| matches!(e, Event::Crowd(_)))
                .count()
        };
        assert_eq!(crowds(&pair.guest_events), 2);
        // The guest's own (crowd ownership on; the game gives it none otherwise).
        assert_eq!(crowds(&pair.host_events), 1);
        assert!(pair.host.crowd.is_empty() && pair.guest.crowd.is_empty());
    }

    #[test]
    fn two_players_connect_and_exchange_state() {
        let mut pair = Pair::new();
        pair.run(0, 2000, &|_| true);
        assert!(pair.host.connected() && pair.guest.connected());
        assert!(matches!(&pair.host_events[0], Event::Connected { name, .. } if name == "guest"));
        assert!(
            matches!(&pair.guest_events[0], Event::Connected { name, session } if name == "host" && *session != 0)
        );
        // 30 a second each way at most, for 2 s (the test's 20 ms steps make it every 40 ms).
        let near = |n: usize| (45..=62).contains(&n);
        assert!(
            near(players(&pair.host_events)),
            "{}",
            players(&pair.host_events)
        );
        assert!(near(players(&pair.guest_events)));
        // The world goes to the guest only.
        assert_eq!(
            pair.guest_events
                .iter()
                .filter(|e| matches!(e, Event::World(_)))
                .count(),
            2
        );
        assert!(
            !pair
                .host_events
                .iter()
                .any(|e| matches!(e, Event::World(_)))
        );
        assert_eq!(pair.host.rtt_ms, Some(0));
        assert_eq!(pair.guest.rtt_ms, Some(0));
    }

    #[test]
    fn a_look_is_sent_until_heard_and_shown_once() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        assert!(pair.host.connected() && pair.guest.connected());
        // Every datagram is lost for a while after the look and the outfit are handed over.
        pair.host
            .looks
            .push(Look::new(crate::proto::LOOK_CROWD, 7, 9, 0.5, &[1, 2, 3]));
        pair.host.crowd_outfits.push(CrowdOutfit {
            rid: 0,
            id: 8,
            model: 3,
            outfit: crate::proto::Outfit::new(&[4, 5]),
        });
        pair.host_events.clear();
        pair.guest_events.clear();
        pair.run(500, 900, &|_| false);
        let looks = |events: &[Event]| {
            events
                .iter()
                .filter(|e| matches!(e, Event::Look(_)))
                .count()
        };
        let outfits = |events: &[Event]| {
            events
                .iter()
                .filter(|e| matches!(e, Event::CrowdOutfit(_)))
                .count()
        };
        assert_eq!(
            (looks(&pair.guest_events), outfits(&pair.guest_events)),
            (0, 0)
        );
        assert!(pair.host.stats.reliable_waiting == 2);
        pair.run(900, 2000, &|_| true);
        assert_eq!(
            (looks(&pair.guest_events), outfits(&pair.guest_events)),
            (1, 1)
        );
        assert_eq!(
            (
                pair.host.stats.reliable_waiting,
                pair.host.stats.reliable_acked
            ),
            (0, 2)
        );
        assert!(pair.host.stats.reliable_resent >= 2);
        let Some(Event::Look(look)) = pair
            .guest_events
            .iter()
            .find(|e| matches!(e, Event::Look(_)))
        else {
            panic!()
        };
        assert_eq!((look.id, look.items()), (7, &[1u32, 2, 3][..]));
    }

    #[test]
    fn half_the_datagrams_lost_still_connects_and_flows() {
        let mut pair = Pair::new();
        // About half, in no regular pattern (a regular one can lose every datagram of one kind).
        pair.run(0, 10_000, &|n| {
            (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) & 1 == 0
        });
        assert!(pair.host.connected() && pair.guest.connected());
        assert!(players(&pair.host_events) > 50);
        assert!(players(&pair.guest_events) > 50);
        assert!(
            !pair
                .host_events
                .iter()
                .any(|e| matches!(e, Event::Disconnected { .. }))
        );
    }

    #[test]
    fn silence_ends_the_connection_and_the_guest_comes_back() {
        let mut pair = Pair::new();
        pair.run(0, 1000, &|_| true);
        pair.run(1000, 6500, &|_| false);
        assert!(!pair.host.connected() && !pair.guest.connected());
        assert!(
            pair.host_events
                .iter()
                .any(|e| matches!(e, Event::Disconnected { .. }))
        );
        assert!(
            pair.guest_events
                .iter()
                .any(|e| matches!(e, Event::Disconnected { .. }))
        );
        assert_eq!(pair.host.peer(), None);
        let first = match &pair.guest_events[0] {
            Event::Connected { session, .. } => *session,
            other => panic!("{other:?}"),
        };
        pair.guest_events.clear();
        pair.run(6500, 8000, &|_| true);
        assert!(pair.host.connected() && pair.guest.connected());
        assert!(
            matches!(&pair.guest_events[0], Event::Connected { session, .. } if *session != first)
        );
    }

    #[test]
    fn another_build_is_refused() {
        let mut host = Session::new(Role::Host, None, Hello::new(BUILD, "host"), 1);
        let mut guest = Session::new(
            Role::Guest,
            Some(addr(HOST)),
            Hello::new(BUILD + 1, "guest"),
            0,
        );
        let (mut to_host, mut to_guest, mut events) = (Outbox::new(), Outbox::new(), Vec::new());
        guest.poll(0, None, None, &mut to_host, &mut events);
        host.on_datagram(0, addr(GUEST), &to_host[0].1, &mut to_guest, &mut events);
        assert!(!host.connected());
        guest.on_datagram(0, addr(HOST), &to_guest[0].1, &mut to_host, &mut events);
        assert_eq!(
            events,
            [Event::Refused {
                reason: REFUSE_BUILD
            }]
        );
    }

    #[test]
    fn a_third_player_is_told_the_host_is_busy() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        let mut third = Session::new(Role::Guest, Some(addr(HOST)), Hello::new(BUILD, "third"), 0);
        let (mut to_host, mut to_third, mut events) = (Outbox::new(), Outbox::new(), Vec::new());
        third.poll(500, None, None, &mut to_host, &mut events);
        pair.host.on_datagram(
            500,
            addr(GUEST + 1),
            &to_host[0].1,
            &mut to_third,
            &mut pair.host_events,
        );
        third.on_datagram(500, addr(HOST), &to_third[0].1, &mut to_host, &mut events);
        assert_eq!(
            events,
            [Event::Refused {
                reason: REFUSE_BUSY
            }]
        );
        assert_eq!(pair.host.peer(), Some(addr(GUEST)));
    }

    #[test]
    fn datagrams_from_elsewhere_or_another_session_are_not_taken() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        let before = players(&pair.host_events);
        let state = PlayerState {
            pos: [9.0; 3],
            ..Default::default()
        };
        let mut out = Outbox::new();
        // The right session from the wrong address.
        let forged = Packet {
            session: pair.host.session,
            seq: 1_000_000,
            body: Body::Player(state),
        }
        .encode();
        pair.host.on_datagram(
            500,
            addr(GUEST + 1),
            &forged,
            &mut out,
            &mut pair.host_events,
        );
        // The right address with the wrong session.
        let stale = Packet {
            session: pair.host.session ^ 2,
            seq: 1_000_000,
            body: Body::Player(state),
        }
        .encode();
        pair.host
            .on_datagram(500, addr(GUEST), &stale, &mut out, &mut pair.host_events);
        // Not a datagram of ours at all.
        pair.host.on_datagram(
            500,
            addr(GUEST),
            b"hello there",
            &mut out,
            &mut pair.host_events,
        );
        assert_eq!(players(&pair.host_events), before);
        assert_eq!(pair.host.stats.foreign, 2);
        assert_eq!(pair.host.stats.malformed, 1);
        assert!(out.is_empty());
    }

    #[test]
    fn an_older_update_is_dropped() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        let before = players(&pair.host_events);
        let old = Packet {
            session: pair.host.session,
            seq: 1,
            body: Body::Player(PlayerState::default()),
        }
        .encode();
        pair.host.on_datagram(
            500,
            addr(GUEST),
            &old,
            &mut Outbox::new(),
            &mut pair.host_events,
        );
        assert_eq!(players(&pair.host_events), before);
        assert_eq!(pair.host.stats.stale, 1);
    }

    #[test]
    fn a_guest_that_starts_again_is_taken_back_at_once() {
        let mut pair = Pair::new();
        pair.run(0, 1000, &|_| true);
        // The guest's game starts again: sequence numbers from 0, HELLO first.
        pair.guest = Session::new(Role::Guest, Some(addr(HOST)), Hello::new(BUILD, "guest"), 0);
        pair.guest_events.clear();
        let before = players(&pair.host_events);
        pair.run(1000, 2000, &|_| true);
        assert!(pair.guest.connected());
        assert!(players(&pair.host_events) >= before + 18);
        assert!(
            !pair
                .host_events
                .iter()
                .any(|e| matches!(e, Event::Disconnected { .. }))
        );
    }

    #[test]
    fn bye_ends_it_on_the_other_side() {
        let mut pair = Pair::new();
        pair.run(0, 500, &|_| true);
        let mut out = Outbox::new();
        pair.guest.bye(&mut out);
        pair.host.on_datagram(
            500,
            addr(GUEST),
            &out[0].1,
            &mut Outbox::new(),
            &mut pair.host_events,
        );
        assert!(!pair.host.connected());
        assert!(pair.host_events.contains(&Event::Disconnected {
            why: "the other player left"
        }));
    }
}

fn kin(state: &PlayerState, mode: u8) -> reckon::Kin {
    reckon::Kin {
        t_ms: state.t_ms,
        pos: state.pos,
        vel: state.vel,
        heading: state.heading,
        mode,
    }
}
