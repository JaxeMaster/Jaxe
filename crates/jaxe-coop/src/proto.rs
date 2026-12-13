//! The wire format: fixed little-endian layouts, every length checked.
//!
//! A datagram is a 12-byte header and one body:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 2 | magic `LC` |
//! | 2 | 1 | protocol version ([`VERSION`]) |
//! | 3 | 1 | body type |
//! | 4 | 4 | session id (0 before the host has given one) |
//! | 8 | 4 | sequence number of the sender, one count for all its datagrams |
//!
//! Bodies: `HELLO`/`WELCOME` 24 bytes (build u64, name 16 bytes), `PLAYER` 44,
//! `WORLD` 16, `PING`/`PONG` 4, `BYE`/`REFUSE` 1, `VEHICLE` 60 (a `PLAYER` body for
//! the vehicle, its pitch and roll, the seat, steering, and the driver's inputs), `OUTFIT` 516 (a count and 64
//! item cells; a peer that does not know it counts it as malformed and goes on),
//! `EVENT` 32 ([`crate::events`]), `CROWD` 8 + 48 per entry (up to [`CROWD_ENTRIES`]; the one body of no fixed length).

/// `LC`, little-endian.
pub const MAGIC: u16 = 0x434C;
pub const VERSION: u8 = 3;
pub const HEADER_LEN: usize = 12;
/// No datagram of ours is larger (well under any path's MTU).
pub const MAX_DATAGRAM: usize = 1200;
pub const NAME_LEN: usize = 16;

const T_HELLO: u8 = 1;
const T_WELCOME: u8 = 2;
const T_PLAYER: u8 = 3;
const T_WORLD: u8 = 4;
const T_PING: u8 = 5;
const T_PONG: u8 = 6;
const T_BYE: u8 = 7;
const T_REFUSE: u8 = 8;
const T_OUTFIT: u8 = 9;
const T_VEHICLE: u8 = 10;
const T_CROWD: u8 = 11;
const T_LOOK: u8 = 12;
const T_CROWD_OUTFIT: u8 = 13;
const T_ACK: u8 = 14;
const T_REPORT: u8 = 15;
const T_EVENT: u8 = 16;

/// One more than the highest datagram type (for counts kept by type).
pub const KINDS: usize = 18;

/// A datagram's type (its fourth byte), for the counts; `KINDS - 1` if out of range.
pub fn kind_of(datagram: &[u8]) -> usize {
    datagram
        .get(3)
        .map_or(KINDS - 1, |&k| usize::from(k).min(KINDS - 1))
}

/// What the counts call each type.
pub fn kind_name(kind: usize) -> &'static str {
    match kind as u8 {
        1 => "hello",
        T_WELCOME => "welcome",
        T_PLAYER => "player",
        T_WORLD => "world",
        T_PING => "ping",
        T_PONG => "pong",
        T_BYE => "bye",
        T_REFUSE => "refuse",
        T_OUTFIT => "outfit",
        T_VEHICLE => "vehicle",
        T_CROWD => "crowd",
        T_LOOK => "look",
        T_CROWD_OUTFIT => "crowd outfit",
        T_ACK => "ack",
        T_REPORT => "report",
        T_EVENT => "event",
        _ => "other",
    }
}

/// The most mod items of a vehicle's look that are sent (a car lists about 140).
pub const LOOK_ITEMS: usize = 240;
const LOOK_HEAD: usize = 20;
/// Whose look: the other player's vehicle, or a vehicle of the host's crowd (by its number).
pub const LOOK_PLAYER_CAR: u8 = 0;
pub const LOOK_CROWD: u8 = 1;

/// The most items of an outfit that are sent.
pub const OUTFIT_ITEMS: usize = 64;

/// The most crowd entries in one datagram (8 + 24 * 48 bytes of body).
pub const CROWD_ENTRIES: usize = 24;
const CROWD_HEAD: usize = 8;
const CROWD_ENTRY: usize = 48;
/// What a crowd entry is.
pub const CROWD_PED: u8 = 0;
pub const CROWD_VEHICLE: u8 = 1;
/// A crowd entry's velocity is sent in centimetres a second, its angles in
/// 1/10000 rad (a heading in 1/65536 of a turn).
const CROWD_SPEED_LIMIT: f32 = 327.0;

/// Why a host refuses a `HELLO`.
pub const REFUSE_BUILD: u8 = 1;
pub const REFUSE_BUSY: u8 = 2;

/// How a player moves, as far as stage 1 tells.
pub const MOVE_STILL: u8 = 0;
pub const MOVE_WALK: u8 = 1;
pub const MOVE_RUN: u8 = 2;
pub const MOVE_SPRINT: u8 = 3;
pub const MOVE_VEHICLE: u8 = 4;

/// `PlayerState::flags`: the screen is faded out (a mission's change of scene, a load).
pub const FLAG_FADED: u8 = 1;
/// A cutscene is playing.
pub const FLAG_CUTSCENE: u8 = 2;
/// A switch between characters is under way.
pub const FLAG_SWITCH: u8 = 4;

/// Coordinates beyond this are not a place in the world.
const WORLD_LIMIT: f32 = 100_000.0;
const SPEED_LIMIT: f32 = 1_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    /// First 8 bytes of the BLAKE3 of the title's executable.
    pub build: u64,
    /// UTF-8, zero padded.
    pub name: [u8; NAME_LEN],
}

impl Hello {
    pub fn new(build: u64, name: &str) -> Self {
        let mut bytes = [0u8; NAME_LEN];
        let mut len = name.len().min(NAME_LEN);
        while !name.is_char_boundary(len) {
            len -= 1;
        }
        bytes[..len].copy_from_slice(&name.as_bytes()[..len]);
        Self { build, name: bytes }
    }

    pub fn name(&self) -> String {
        let end = self.name.iter().position(|&b| b == 0).unwrap_or(NAME_LEN);
        String::from_utf8_lossy(&self.name[..end])
            .chars()
            .filter(|c| !c.is_control())
            .collect()
    }
}

/// One player's own character, as its game simulates it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerState {
    /// Sender's clock, milliseconds (wraps).
    pub t_ms: u32,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    /// Radians.
    pub heading: f32,
    /// The ped's 64-bit model key.
    pub model: u64,
    pub move_state: u8,
    pub flags: u8,
    pub health: u16,
}

/// The vehicle a player is in, sent while they are in one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VehicleState {
    /// The vehicle's own position, velocity, heading and model key (move state
    /// [`MOVE_VEHICLE`]).
    pub state: PlayerState,
    /// Radians, as the game's entity rotation gives them (x and y; z is the heading).
    pub pitch: f32,
    pub roll: f32,
    /// The player's seat: -1 the driver's, 0 the front passenger's, and on.
    pub seat: i8,
    /// The front wheels' steering angle, radians (on the wire in thousandths, in what were
    /// spare bytes: an older sender's zero reads as straight ahead).
    pub steer: f32,
    /// What the driver pressed this frame, when the sender could read it.
    pub input: Option<CarInput>,
}

/// A driver's controls as the game takes them: throttle -1 to 1 (the pad's brake
/// trigger reads as a negative throttle, and reverses a stopped car), brake and
/// handbrake 0 to 1, steering -1 to 1 (positive turns left). On the wire each is a signed byte in
/// hundred-twenty-sevenths.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CarInput {
    pub throttle: f32,
    pub brake: f32,
    pub steer: f32,
    pub handbrake: f32,
}

impl CarInput {
    fn put(&self, out: &mut Vec<u8>) {
        for v in [self.throttle, self.brake, self.steer, self.handbrake] {
            let v = if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            out.push((v * 127.0).round() as i8 as u8);
        }
    }

    fn get(b: [u8; 4]) -> Self {
        let f = |i: usize| f32::from(b[i] as i8) / 127.0;
        CarInput {
            throttle: f(0),
            brake: f(1).max(0.0),
            steer: f(2),
            handbrake: f(3).max(0.0),
        }
    }
}

/// The host's clock and weather.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldState {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub weather_prev: u32,
    pub weather_next: u32,
    /// 0 = all `weather_prev`, 1 = all `weather_next`.
    pub blend: f32,
}

/// What a player's character wears: the game's own outfit items, each a kit
/// hash (low 32 bits) and the hash of that kit's state (high 32 bits), body
/// and head kits included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outfit {
    pub count: u8,
    pub items: [u64; OUTFIT_ITEMS],
}

impl Outfit {
    pub fn new(items: &[u64]) -> Self {
        let mut outfit = Self {
            count: items.len().min(OUTFIT_ITEMS) as u8,
            items: [0; OUTFIT_ITEMS],
        };
        outfit.items[..outfit.count as usize].copy_from_slice(&items[..outfit.count as usize]);
        outfit
    }

    pub fn items(&self) -> &[u64] {
        &self.items[..self.count as usize]
    }
}

/// What one of the host's crowd wears (by its number), for the guest's copy of the
/// same model to be dressed the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrowdOutfit {
    /// Its number as a thing sent until heard ([`crate::reliable`]); 0 if sent only once.
    pub rid: u16,
    pub id: u16,
    pub model: u64,
    pub outfit: Outfit,
}

/// The numbers of the things sent until heard that have been ([`crate::reliable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acks {
    pub count: u8,
    pub numbers: [u16; crate::reliable::ACKS],
}

impl Acks {
    pub fn new(numbers: &[u16]) -> Self {
        let mut acks = Self {
            count: numbers.len().min(crate::reliable::ACKS) as u8,
            numbers: [0; crate::reliable::ACKS],
        };
        acks.numbers[..acks.count as usize].copy_from_slice(&numbers[..acks.count as usize]);
        acks
    }

    pub fn numbers(&self) -> &[u16] {
        &self.numbers[..self.count as usize]
    }
}

/// A vehicle's look: the mod items fitted on it (paint, livery, tint, wheels, parts)
/// and its dirt, for the copy of the same model to be made the same.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// [`LOOK_PLAYER_CAR`] or [`LOOK_CROWD`].
    pub kind: u8,
    /// Its number as a thing sent until heard ([`crate::reliable`]); 0 if sent only once.
    pub rid: u16,
    /// The crowd entry's number (0 for the player's vehicle).
    pub id: u16,
    pub model: u64,
    /// 0 to 1.
    pub dirt: f32,
    pub count: u16,
    pub items: [u32; LOOK_ITEMS],
}

impl Default for Look {
    fn default() -> Self {
        Self {
            kind: 0,
            rid: 0,
            id: 0,
            model: 0,
            dirt: 0.0,
            count: 0,
            items: [0; LOOK_ITEMS],
        }
    }
}

impl Look {
    pub fn new(kind: u8, id: u16, model: u64, dirt: f32, items: &[u32]) -> Self {
        let mut look = Self {
            kind,
            id,
            model,
            dirt,
            count: items.len().min(LOOK_ITEMS) as u16,
            ..Self::default()
        };
        look.items[..look.count as usize].copy_from_slice(&items[..look.count as usize]);
        look
    }

    pub fn items(&self) -> &[u32] {
        &self.items[..self.count as usize]
    }
}

/// One ped or vehicle of the host's crowd, whole in itself (no other entry or
/// datagram is needed to show it).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdEntry {
    /// The host's number for it while it lives (never 0).
    pub id: u16,
    /// [`CROWD_PED`] or [`CROWD_VEHICLE`].
    pub kind: u8,
    /// A ped's move state; unused for a vehicle.
    pub move_state: u8,
    pub model: u64,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    /// Radians.
    pub heading: f32,
    /// A vehicle's pitch, roll and steering angle, radians.
    pub pitch: f32,
    pub roll: f32,
    pub steer: f32,
    /// The model of the ped at a vehicle's wheel (0: nobody drives it).
    pub driver: u64,
}

/// A part of the host's crowd as it was at `t_ms` on the host's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crowd {
    pub t_ms: u32,
    /// Counts the host's looks at its crowd; every part of one look has the same.
    pub snapshot: u16,
    /// This is the last part of its look (every entry not in one of its parts is gone).
    pub last: bool,
    pub count: u8,
    pub entries: [CrowdEntry; CROWD_ENTRIES],
}

impl Default for Crowd {
    fn default() -> Self {
        Self {
            t_ms: 0,
            snapshot: 0,
            last: false,
            count: 0,
            entries: [CrowdEntry::default(); CROWD_ENTRIES],
        }
    }
}

impl Crowd {
    pub fn entries(&self) -> &[CrowdEntry] {
        &self.entries[..self.count as usize]
    }

    /// Adds `entry`, or gives it back when this part is full.
    pub fn push(&mut self, entry: CrowdEntry) -> Result<(), CrowdEntry> {
        let slot = self.entries.get_mut(self.count as usize).ok_or(entry)?;
        *slot = entry;
        self.count += 1;
        Ok(())
    }
}

fn to_units(v: f32, per: f32) -> i16 {
    (v * per).round().clamp(-32_767.0, 32_767.0) as i16
}

fn put_crowd(out: &mut Vec<u8>, c: &Crowd) {
    out.extend(c.t_ms.to_le_bytes());
    out.extend(c.snapshot.to_le_bytes());
    out.extend([c.count, u8::from(c.last)]);
    for e in c.entries() {
        out.extend(e.id.to_le_bytes());
        out.extend([e.kind, e.move_state]);
        let turn = (e.heading.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * 65_536.0)
            .round() as u32 as u16;
        out.extend(turn.to_le_bytes());
        out.extend(to_units(e.steer, 10_000.0).to_le_bytes());
        out.extend(e.model.to_le_bytes());
        for v in e.pos {
            out.extend(v.to_le_bytes());
        }
        for v in e.vel {
            out.extend(
                to_units(v.clamp(-CROWD_SPEED_LIMIT, CROWD_SPEED_LIMIT), 100.0).to_le_bytes(),
            );
        }
        out.extend(to_units(e.pitch, 10_000.0).to_le_bytes());
        out.extend(to_units(e.roll, 10_000.0).to_le_bytes());
        out.extend([0, 0]);
        out.extend(e.driver.to_le_bytes());
    }
}

fn get_crowd(r: &mut Reader) -> Result<Crowd, DecodeError> {
    let mut c = Crowd {
        t_ms: r.u32(),
        snapshot: r.u16(),
        ..Crowd::default()
    };
    let (count, last) = (r.u8(), r.u8());
    if count as usize > CROWD_ENTRIES || last > 1 || r.0.len() != count as usize * CROWD_ENTRY {
        return Err(DecodeError::Length(T_CROWD));
    }
    c.last = last == 1;
    let units = |v: u16, per: f32| f32::from(v as i16) / per;
    for _ in 0..count {
        let id = r.u16();
        let (kind, move_state) = (r.u8(), r.u8());
        let heading = f32::from(r.u16()) / 65_536.0 * std::f32::consts::TAU;
        let steer = units(r.u16(), 10_000.0);
        let model = r.u64();
        let pos = r.vec3();
        let vel = [
            units(r.u16(), 100.0),
            units(r.u16(), 100.0),
            units(r.u16(), 100.0),
        ];
        let (pitch, roll) = (units(r.u16(), 10_000.0), units(r.u16(), 10_000.0));
        let _pad = r.u16();
        let driver = r.u64();
        let sane = id != 0
            && model != 0
            && kind <= CROWD_VEHICLE
            && move_state <= MOVE_VEHICLE
            && (kind == CROWD_VEHICLE || driver == 0)
            && pos.iter().all(|v| v.is_finite() && v.abs() <= WORLD_LIMIT);
        if !sane {
            return Err(DecodeError::Value);
        }
        let entry = CrowdEntry {
            id,
            kind,
            move_state,
            model,
            pos,
            vel,
            heading,
            pitch,
            roll,
            steer,
            driver,
        };
        let _ = c.push(entry);
    }
    Ok(c)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Body {
    Hello(Hello),
    Welcome(Hello),
    Player(PlayerState),
    World(WorldState),
    Outfit(Outfit),
    Vehicle(VehicleState),
    Crowd(Crowd),
    Look(Look),
    CrowdOutfit(CrowdOutfit),
    Ack(Acks),
    Report(crate::report::Report),
    /// A one-off happening, sent until heard ([`crate::events`]).
    Event(crate::events::Event),
    Ping {
        t_ms: u32,
    },
    Pong {
        t_ms: u32,
    },
    Bye {
        reason: u8,
    },
    Refuse {
        reason: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Packet {
    pub session: u32,
    pub seq: u32,
    pub body: Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    TooLong,
    Magic,
    Version(u8),
    Type(u8),
    /// A body of the wrong length for its type.
    Length(u8),
    /// A number no game would send (not finite, out of the world, no such hour).
    Value,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().unwrap_or([0; N])
    }
    fn u8(&mut self) -> u8 {
        self.bytes::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.bytes())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.bytes())
    }
    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.bytes())
    }
    fn vec3(&mut self) -> [f32; 3] {
        [self.f32(), self.f32(), self.f32()]
    }
}

fn body_len(kind: u8) -> Option<usize> {
    Some(match kind {
        T_HELLO | T_WELCOME => 8 + NAME_LEN,
        T_PLAYER => 44,
        T_WORLD => 16,
        T_OUTFIT => 4 + 8 * OUTFIT_ITEMS,
        T_CROWD_OUTFIT => 16 + 8 * OUTFIT_ITEMS,
        T_ACK => 4 + 2 * crate::reliable::ACKS,
        T_REPORT => 4 + 4 * crate::report::N,
        T_VEHICLE => 60,
        T_EVENT => crate::events::LEN,
        T_PING | T_PONG => 4,
        T_BYE | T_REFUSE => 1,
        _ => return None,
    })
}

fn put_player(out: &mut Vec<u8>, p: &PlayerState) {
    out.extend(p.t_ms.to_le_bytes());
    for v in p.pos.iter().chain(&p.vel) {
        out.extend(v.to_le_bytes());
    }
    out.extend(p.heading.to_le_bytes());
    out.extend(p.model.to_le_bytes());
    out.push(p.move_state);
    out.push(p.flags);
    out.extend(p.health.to_le_bytes());
}

fn get_player(r: &mut Reader) -> Result<PlayerState, DecodeError> {
    let p = PlayerState {
        t_ms: r.u32(),
        pos: r.vec3(),
        vel: r.vec3(),
        heading: r.f32(),
        model: r.u64(),
        move_state: r.u8(),
        flags: r.u8(),
        health: r.u16(),
    };
    let sane = p
        .pos
        .iter()
        .all(|v| v.is_finite() && v.abs() <= WORLD_LIMIT)
        && p.vel
            .iter()
            .all(|v| v.is_finite() && v.abs() <= SPEED_LIMIT)
        && p.heading.is_finite()
        && p.heading.abs() <= 100.0
        && p.move_state <= MOVE_VEHICLE;
    if sane { Ok(p) } else { Err(DecodeError::Value) }
}

fn put_outfit(out: &mut Vec<u8>, o: &Outfit) {
    out.extend([o.count, 0, 0, 0]);
    for item in o.items {
        out.extend(item.to_le_bytes());
    }
}

fn get_outfit(r: &mut Reader) -> Result<Outfit, DecodeError> {
    let (count, _pad) = (r.u8(), r.bytes::<3>());
    let mut items = [0u64; OUTFIT_ITEMS];
    for item in &mut items {
        *item = r.u64();
    }
    // The cells past the count are zero, and no item is.
    let n = count as usize;
    if n > OUTFIT_ITEMS || items[..n].contains(&0) || items[n..].iter().any(|&i| i != 0) {
        return Err(DecodeError::Value);
    }
    Ok(Outfit { count, items })
}

impl Packet {
    pub fn encode(&self) -> Vec<u8> {
        let kind = match self.body {
            Body::Hello(_) => T_HELLO,
            Body::Welcome(_) => T_WELCOME,
            Body::Player(_) => T_PLAYER,
            Body::World(_) => T_WORLD,
            Body::Outfit(_) => T_OUTFIT,
            Body::Vehicle(_) => T_VEHICLE,
            Body::Crowd(_) => T_CROWD,
            Body::Look(_) => T_LOOK,
            Body::CrowdOutfit(_) => T_CROWD_OUTFIT,
            Body::Event(_) => T_EVENT,
            Body::Ack(_) => T_ACK,
            Body::Report(_) => T_REPORT,
            Body::Ping { .. } => T_PING,
            Body::Pong { .. } => T_PONG,
            Body::Bye { .. } => T_BYE,
            Body::Refuse { .. } => T_REFUSE,
        };
        let mut out = Vec::with_capacity(HEADER_LEN + 44);
        out.extend(MAGIC.to_le_bytes());
        out.push(VERSION);
        out.push(kind);
        out.extend(self.session.to_le_bytes());
        out.extend(self.seq.to_le_bytes());
        match &self.body {
            Body::Hello(h) | Body::Welcome(h) => {
                out.extend(h.build.to_le_bytes());
                out.extend(h.name);
            }
            Body::Player(p) => put_player(&mut out, p),
            Body::Vehicle(v) => {
                put_player(&mut out, &v.state);
                out.extend(v.pitch.to_le_bytes());
                out.extend(v.roll.to_le_bytes());
                let steer = (v.steer * 1000.0).round().clamp(-32_000.0, 32_000.0) as i16;
                let [lo, hi] = steer.to_le_bytes();
                out.extend([v.seat as u8, lo, hi, u8::from(v.input.is_some())]);
                v.input.unwrap_or_default().put(&mut out);
            }
            Body::Crowd(c) => put_crowd(&mut out, c),
            Body::Look(l) => {
                out.extend([l.kind, 0]);
                out.extend(l.id.to_le_bytes());
                out.extend(l.model.to_le_bytes());
                out.extend(l.dirt.to_le_bytes());
                out.extend(l.count.to_le_bytes());
                out.extend(l.rid.to_le_bytes());
                for item in l.items() {
                    out.extend(item.to_le_bytes());
                }
            }
            Body::World(w) => {
                out.extend([w.hour, w.minute, w.second, 0]);
                out.extend(w.weather_prev.to_le_bytes());
                out.extend(w.weather_next.to_le_bytes());
                out.extend(w.blend.to_le_bytes());
            }
            Body::Outfit(o) => put_outfit(&mut out, o),
            Body::Event(e) => out.extend(e.encode()),
            Body::CrowdOutfit(c) => {
                out.extend(c.id.to_le_bytes());
                out.extend(c.rid.to_le_bytes());
                out.extend(c.model.to_le_bytes());
                put_outfit(&mut out, &c.outfit);
            }
            Body::Report(r) => {
                out.extend(r.t_ms.to_le_bytes());
                for v in r.values {
                    out.extend(v.to_le_bytes());
                }
            }
            Body::Ack(a) => {
                out.extend([a.count, 0, 0, 0]);
                for n in a.numbers {
                    out.extend(n.to_le_bytes());
                }
            }
            Body::Ping { t_ms } | Body::Pong { t_ms } => out.extend(t_ms.to_le_bytes()),
            Body::Bye { reason } | Body::Refuse { reason } => out.push(*reason),
        }
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() < HEADER_LEN {
            return Err(DecodeError::TooShort);
        }
        if data.len() > MAX_DATAGRAM {
            return Err(DecodeError::TooLong);
        }
        let mut r = Reader(data);
        if r.u16() != MAGIC {
            return Err(DecodeError::Magic);
        }
        let version = r.u8();
        if version != VERSION {
            return Err(DecodeError::Version(version));
        }
        let kind = r.u8();
        let session = r.u32();
        let seq = r.u32();
        if kind == T_CROWD {
            if r.0.len() < CROWD_HEAD {
                return Err(DecodeError::Length(kind));
            }
            return Ok(Self {
                session,
                seq,
                body: Body::Crowd(get_crowd(&mut r)?),
            });
        }
        if kind == T_LOOK {
            if r.0.len() < LOOK_HEAD {
                return Err(DecodeError::Length(kind));
            }
            let (look_kind, _pad, id, model, dirt, count, rid) =
                (r.u8(), r.u8(), r.u16(), r.u64(), r.f32(), r.u16(), r.u16());
            let n = count as usize;
            if n > LOOK_ITEMS || r.0.len() != n * 4 {
                return Err(DecodeError::Length(kind));
            }
            if look_kind > LOOK_CROWD || !(0.0..=1.0).contains(&dirt) {
                return Err(DecodeError::Value);
            }
            let mut look = Look {
                kind: look_kind,
                rid,
                id,
                model,
                dirt,
                count,
                ..Look::default()
            };
            for item in &mut look.items[..n] {
                *item = r.u32();
            }
            return Ok(Self {
                session,
                seq,
                body: Body::Look(look),
            });
        }
        let want = body_len(kind).ok_or(DecodeError::Type(kind))?;
        if r.0.len() != want {
            return Err(DecodeError::Length(kind));
        }
        let body = match kind {
            T_HELLO | T_WELCOME => {
                let hello = Hello {
                    build: r.u64(),
                    name: r.bytes(),
                };
                if kind == T_HELLO {
                    Body::Hello(hello)
                } else {
                    Body::Welcome(hello)
                }
            }
            T_PLAYER => Body::Player(get_player(&mut r)?),
            T_VEHICLE => {
                let mut v = VehicleState {
                    state: get_player(&mut r)?,
                    pitch: r.f32(),
                    roll: r.f32(),
                    seat: r.u8() as i8,
                    steer: 0.0,
                    input: None,
                };
                let spare = r.bytes::<3>();
                v.steer = f32::from(i16::from_le_bytes([spare[0], spare[1]])) / 1000.0;
                let input = CarInput::get(r.bytes::<4>());
                v.input = (spare[2] & 1 != 0).then_some(input);
                let angle = |a: f32| a.is_finite() && a.abs() <= 100.0;
                if !angle(v.pitch) || !angle(v.roll) || !(-1..=15).contains(&v.seat) {
                    return Err(DecodeError::Value);
                }
                Body::Vehicle(v)
            }
            T_WORLD => {
                let (hour, minute, second, _pad) = (r.u8(), r.u8(), r.u8(), r.u8());
                let w = WorldState {
                    hour,
                    minute,
                    second,
                    weather_prev: r.u32(),
                    weather_next: r.u32(),
                    blend: r.f32(),
                };
                if hour > 23 || minute > 59 || second > 59 || !(0.0..=1.0).contains(&w.blend) {
                    return Err(DecodeError::Value);
                }
                Body::World(w)
            }
            T_OUTFIT => Body::Outfit(get_outfit(&mut r)?),
            T_EVENT => Body::Event(
                crate::events::Event::decode(&r.bytes::<{ crate::events::LEN }>())
                    .map_err(|_| DecodeError::Value)?,
            ),
            T_CROWD_OUTFIT => {
                let (id, rid, model) = (r.u16(), r.u16(), r.u64());
                Body::CrowdOutfit(CrowdOutfit {
                    rid,
                    id,
                    model,
                    outfit: get_outfit(&mut r)?,
                })
            }
            T_REPORT => {
                let mut report = crate::report::Report {
                    t_ms: r.u32(),
                    ..Default::default()
                };
                for v in &mut report.values {
                    *v = r.u32() as i32;
                }
                Body::Report(report)
            }
            T_ACK => {
                let (count, _pad) = (r.u8(), r.bytes::<3>());
                let mut numbers = [0u16; crate::reliable::ACKS];
                for n in &mut numbers {
                    *n = r.u16();
                }
                let n = count as usize;
                if n > crate::reliable::ACKS
                    || numbers[..n].contains(&0)
                    || numbers[n..].iter().any(|&x| x != 0)
                {
                    return Err(DecodeError::Value);
                }
                Body::Ack(Acks { count, numbers })
            }
            T_PING => Body::Ping { t_ms: r.u32() },
            T_PONG => Body::Pong { t_ms: r.u32() },
            T_BYE => Body::Bye { reason: r.u8() },
            _ => Body::Refuse { reason: r.u8() },
        };
        Ok(Self { session, seq, body })
    }
}

/// Whether sequence number `a` is newer than `b` (they wrap).
pub fn newer(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) < 0x8000_0000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_round_trip_and_bad_ones_are_refused() {
        let items: Vec<u32> = (1..=140).collect();
        let look = Look::new(LOOK_CROWD, 7, 0x45F4_1128_D3E3_CCE2, 0.25, &items);
        let packet = Packet {
            session: 1,
            seq: 2,
            body: Body::Look(look),
        };
        let bytes = packet.encode();
        assert!(bytes.len() <= MAX_DATAGRAM);
        assert_eq!(Packet::decode(&bytes), Ok(packet));
        assert_eq!(
            Packet::decode(&bytes[..bytes.len() - 1]),
            Err(DecodeError::Length(T_LOOK))
        );
        let full = Packet {
            session: 1,
            seq: 2,
            body: Body::Look(Look::new(LOOK_PLAYER_CAR, 0, 1, 1.0, &[9; 300])),
        };
        assert!(full.encode().len() <= MAX_DATAGRAM);
        let mut bad = Look::new(LOOK_CROWD, 1, 1, 0.5, &[1]);
        bad.dirt = 2.0;
        assert_eq!(
            Packet::decode(
                &Packet {
                    session: 1,
                    seq: 2,
                    body: Body::Look(bad)
                }
                .encode()
            ),
            Err(DecodeError::Value)
        );
    }

    #[test]
    fn vehicles_round_trip_and_bad_ones_are_refused() {
        let vehicle = VehicleState {
            state: PlayerState {
                move_state: MOVE_VEHICLE,
                ..player()
            },
            pitch: 0.1,
            roll: -0.2,
            seat: -1,
            steer: -0.25,
            input: Some(CarInput {
                throttle: 1.0,
                brake: 0.0,
                steer: -1.0,
                handbrake: 0.0,
            }),
        };
        let packet = Packet {
            session: 3,
            seq: 9,
            body: Body::Vehicle(vehicle),
        };
        let bytes = packet.encode();
        assert_eq!(Packet::decode(&bytes), Ok(packet));
        // No such seat; a roll that is not a number.
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 52] = 16;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 48..HEADER_LEN + 52].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
    }

    #[test]
    fn outfits_round_trip_and_bad_ones_are_refused() {
        let outfit = Outfit::new(&[0x44E2_1C90_BB5A_E258, 0xC6AA_D2B1_02C1_1CE8, 7]);
        let packet = Packet {
            session: 3,
            seq: 9,
            body: Body::Outfit(outfit),
        };
        let bytes = packet.encode();
        assert_eq!(Packet::decode(&bytes), Ok(packet));
        assert_eq!(
            outfit.items(),
            &[0x44E2_1C90_BB5A_E258, 0xC6AA_D2B1_02C1_1CE8, 7]
        );
        // A count past the cells, a zero item inside the count, an item past the count.
        let mut bad = bytes.clone();
        bad[HEADER_LEN] = 65;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 4..HEADER_LEN + 12].fill(0);
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 4 + 8 * 5] = 1;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        assert_eq!(
            Packet::decode(&bytes[..bytes.len() - 1]),
            Err(DecodeError::Length(T_OUTFIT))
        );
        // More than fits is cut.
        assert_eq!(Outfit::new(&[5; 80]).count, 64);
    }

    fn player() -> PlayerState {
        PlayerState {
            t_ms: 123_456,
            pos: [-1234.5, 678.25, 31.0],
            vel: [1.5, -2.0, 0.0],
            heading: -1.25,
            model: 0x6B13_B6B4_3F95_9856,
            move_state: MOVE_RUN,
            flags: 1,
            health: 200,
        }
    }

    #[test]
    fn every_body_round_trips() {
        let hello = Hello::new(0xb99f_876b_74d4_a77f, "Xén");
        let bodies = [
            Body::Hello(hello),
            Body::Welcome(hello),
            Body::Player(player()),
            Body::World(WorldState {
                hour: 23,
                minute: 59,
                second: 58,
                weather_prev: 7,
                weather_next: 9,
                blend: 0.5,
            }),
            Body::Ping { t_ms: 5 },
            Body::Pong { t_ms: 6 },
            Body::Bye { reason: 0 },
            Body::Refuse {
                reason: REFUSE_BUSY,
            },
        ];
        for (i, body) in bodies.into_iter().enumerate() {
            let packet = Packet {
                session: 0xDEAD_BEEF,
                seq: i as u32,
                body,
            };
            let bytes = packet.encode();
            assert!(bytes.len() <= MAX_DATAGRAM);
            assert_eq!(Packet::decode(&bytes), Ok(packet));
        }
        assert_eq!(hello.name(), "Xén");
    }

    #[test]
    fn sizes_are_the_documented_ones() {
        let size = |body| {
            Packet {
                session: 0,
                seq: 0,
                body,
            }
            .encode()
            .len()
        };
        assert_eq!(size(Body::Player(player())), 56);
        assert_eq!(size(Body::World(WorldState::default())), 28);
        assert_eq!(size(Body::Outfit(Outfit::new(&[1, 2]))), 528);
        let crowd_outfit = CrowdOutfit {
            rid: 9,
            id: 3,
            model: 0x1234,
            outfit: Outfit::new(&[1, 2]),
        };
        assert_eq!(size(Body::CrowdOutfit(crowd_outfit)), 540);
        let packet = Packet {
            session: 1,
            seq: 2,
            body: Body::CrowdOutfit(crowd_outfit),
        };
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        let mut report = crate::report::Report {
            t_ms: 77,
            ..Default::default()
        };
        report.set(crate::report::F::ClockS, 86_399);
        report.set(crate::report::F::ApartM, -1);
        let packet = Packet {
            session: 1,
            seq: 5,
            body: Body::Report(report),
        };
        assert!(packet.encode().len() <= MAX_DATAGRAM);
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        let acks = Packet {
            session: 1,
            seq: 3,
            body: Body::Ack(Acks::new(&[5, 6, 700])),
        };
        assert_eq!(acks.encode().len(), 80);
        assert_eq!(Packet::decode(&acks.encode()), Ok(acks));
        let mut look = Look::new(LOOK_CROWD, 7, 1, 0.0, &[1, 2]);
        look.rid = 0xBEEF;
        let packet = Packet {
            session: 1,
            seq: 4,
            body: Body::Look(look),
        };
        assert_eq!(Packet::decode(&packet.encode()), Ok(packet));
        assert_eq!(size(Body::Vehicle(VehicleState::default())), 72);
        assert_eq!(size(Body::Hello(Hello::new(0, ""))), 36);
        assert_eq!(size(Body::Ping { t_ms: 0 }), 16);
    }

    #[test]
    fn bad_datagrams_are_refused() {
        let good = Packet {
            session: 1,
            seq: 2,
            body: Body::Player(player()),
        }
        .encode();
        assert_eq!(Packet::decode(&good[..5]), Err(DecodeError::TooShort));
        assert_eq!(
            Packet::decode(&good[..good.len() - 1]),
            Err(DecodeError::Length(T_PLAYER))
        );
        let mut long = good.clone();
        long.push(0);
        assert_eq!(Packet::decode(&long), Err(DecodeError::Length(T_PLAYER)));
        assert_eq!(
            Packet::decode(&vec![0u8; MAX_DATAGRAM + 1]),
            Err(DecodeError::TooLong)
        );
        let mut magic = good.clone();
        magic[0] = b'X';
        assert_eq!(Packet::decode(&magic), Err(DecodeError::Magic));
        let mut version = good.clone();
        version[2] = 9;
        assert_eq!(Packet::decode(&version), Err(DecodeError::Version(9)));
        let mut kind = good.clone();
        kind[3] = 99;
        assert_eq!(Packet::decode(&kind), Err(DecodeError::Type(99)));
    }

    #[test]
    fn numbers_no_game_sends_are_refused() {
        let mut p = player();
        p.pos[1] = f32::NAN;
        let bytes = Packet {
            session: 1,
            seq: 2,
            body: Body::Player(p),
        }
        .encode();
        assert_eq!(Packet::decode(&bytes), Err(DecodeError::Value));
        let mut p = player();
        p.pos[0] = 1.0e9;
        let bytes = Packet {
            session: 1,
            seq: 2,
            body: Body::Player(p),
        }
        .encode();
        assert_eq!(Packet::decode(&bytes), Err(DecodeError::Value));
        let mut p = player();
        p.move_state = 200;
        let bytes = Packet {
            session: 1,
            seq: 2,
            body: Body::Player(p),
        }
        .encode();
        assert_eq!(Packet::decode(&bytes), Err(DecodeError::Value));
        let w = WorldState {
            hour: 24,
            ..Default::default()
        };
        let bytes = Packet {
            session: 1,
            seq: 2,
            body: Body::World(w),
        }
        .encode();
        assert_eq!(Packet::decode(&bytes), Err(DecodeError::Value));
    }

    fn crowd(n: usize) -> Crowd {
        let mut c = Crowd {
            t_ms: 77,
            snapshot: 65_535,
            last: true,
            ..Crowd::default()
        };
        for i in 0..n {
            let vehicle = i % 2 == 1;
            let entry = CrowdEntry {
                id: i as u16 + 1,
                kind: if vehicle { CROWD_VEHICLE } else { CROWD_PED },
                move_state: if vehicle { 0 } else { MOVE_WALK },
                model: 0x1234_5678_9ABC_DEF0 + i as u64,
                pos: [-2266.25 + i as f32, -891.5, 10.125],
                vel: [12.34, -0.5, 0.01],
                heading: 1.5,
                pitch: if vehicle { 0.05 } else { 0.0 },
                roll: if vehicle { -0.02 } else { 0.0 },
                steer: if vehicle { 0.3 } else { 0.0 },
                driver: if vehicle { 0x55 } else { 0 },
            };
            c.push(entry).expect("room");
        }
        c
    }

    #[test]
    fn crowds_round_trip_within_their_units() {
        for n in [0, 1, CROWD_ENTRIES] {
            let packet = Packet {
                session: 4,
                seq: 8,
                body: Body::Crowd(crowd(n)),
            };
            let bytes = packet.encode();
            assert_eq!(bytes.len(), HEADER_LEN + 8 + 48 * n);
            assert!(bytes.len() <= MAX_DATAGRAM);
            let Ok(Packet {
                body: Body::Crowd(back),
                ..
            }) = Packet::decode(&bytes)
            else {
                panic!("decodes")
            };
            let sent = crowd(n);
            assert_eq!(
                (back.t_ms, back.snapshot, back.last, back.count),
                (77, 65_535, true, n as u8)
            );
            for (a, b) in back.entries().iter().zip(sent.entries()) {
                assert_eq!(
                    (a.id, a.kind, a.move_state, a.model, a.pos, a.driver),
                    (b.id, b.kind, b.move_state, b.model, b.pos, b.driver)
                );
                for (x, y) in a.vel.iter().zip(&b.vel) {
                    assert!((x - y).abs() <= 0.005, "{x} {y}");
                }
                for (x, y) in [
                    (a.heading, b.heading),
                    (a.pitch, b.pitch),
                    (a.roll, b.roll),
                    (a.steer, b.steer),
                ] {
                    assert!((x - y).abs() <= 1e-4, "{x} {y}");
                }
            }
        }
        let mut full = crowd(CROWD_ENTRIES);
        assert!(full.push(CrowdEntry::default()).is_err());
        full.count = 0;
        // A negative heading comes back as the same direction.
        full.push(CrowdEntry {
            id: 1,
            model: 1,
            heading: -1.0,
            ..Default::default()
        })
        .expect("room");
        let bytes = Packet {
            session: 0,
            seq: 0,
            body: Body::Crowd(full),
        }
        .encode();
        let Ok(Packet {
            body: Body::Crowd(back),
            ..
        }) = Packet::decode(&bytes)
        else {
            panic!("decodes")
        };
        assert!((back.entries[0].heading - (std::f32::consts::TAU - 1.0)).abs() < 1e-3);
    }

    #[test]
    fn bad_crowds_are_refused() {
        let bytes = Packet {
            session: 0,
            seq: 0,
            body: Body::Crowd(crowd(3)),
        }
        .encode();
        // One byte short or over; a count the bytes do not hold; past the most entries.
        assert_eq!(
            Packet::decode(&bytes[..bytes.len() - 1]),
            Err(DecodeError::Length(T_CROWD))
        );
        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(Packet::decode(&long), Err(DecodeError::Length(T_CROWD)));
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 6] = 4;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Length(T_CROWD)));
        assert_eq!(
            Packet::decode(&bytes[..HEADER_LEN + 7]),
            Err(DecodeError::Length(T_CROWD))
        );
        // Id 0; a kind there is none of; a ped with a driver; a position out of the world.
        let entry = HEADER_LEN + 8;
        let mut bad = bytes.clone();
        bad[entry..entry + 2].fill(0);
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[entry + 2] = 7;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[entry + 40] = 1;
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
        let mut bad = bytes.clone();
        bad[entry + 16..entry + 20].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(Packet::decode(&bad), Err(DecodeError::Value));
    }

    #[test]
    fn a_long_name_is_cut_at_a_character() {
        let hello = Hello::new(1, "ABCDEFGHIJKLMNOé");
        assert_eq!(hello.name(), "ABCDEFGHIJKLMNO");
    }

    #[test]
    fn sequence_numbers_wrap() {
        assert!(newer(1, 0));
        assert!(!newer(0, 1));
        assert!(!newer(5, 5));
        assert!(newer(3, u32::MAX - 2));
        assert!(!newer(u32::MAX - 2, 3));
    }
}
