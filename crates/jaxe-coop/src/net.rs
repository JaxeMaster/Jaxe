//! The UDP layer: one socket and one thread of our own. The game's thread
//! never touches the socket; it leaves its own state in [`Shared`] and reads
//! the other player's from it.
//!
//! The socket is opened by jaxe itself (not through the title's Winsock
//! imports), so the loopback-only rule of `jaxe-hle`'s `net.rs` does not
//! apply to it.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::proto::{
    Crowd, CrowdOutfit, Hello, Look, MAX_DATAGRAM, Outfit, PlayerState, REFUSE_BUILD, REFUSE_BUSY,
    VehicleState, WorldState,
};
use crate::session::{Event, Outbox, Role, Session, Stats};
use crate::smooth::Buffer;

/// What the game's thread and the network thread hand each other.
#[derive(Default)]
pub struct Shared {
    /// This player's own state, written every game frame (`None`: not in the world).
    pub local: Option<PlayerState>,
    /// The host's clock and weather to send (host only).
    pub world_out: Option<WorldState>,
    /// The other player's updates.
    pub remote: Buffer,
    /// The host's clock and weather as last received (guest only), with a
    /// count that rises with each one.
    pub world_in: Option<(u64, WorldState)>,
    /// What this player wears, to send, and what the other one wears.
    pub outfit_out: Option<Outfit>,
    pub outfit_in: Option<Outfit>,
    /// The vehicle this player is in, to send; the other player's vehicle updates
    /// (smoothed as their own are) and the newest one whole.
    pub vehicle_out: Option<VehicleState>,
    pub remote_vehicle: Buffer,
    pub vehicle_in: Option<VehicleState>,
    /// Host: parts of its crowd to send. Guest: parts of the host's as they arrived (at
    /// that time), the game taking them; the oldest are dropped past [`CROWD_KEEP`].
    pub crowd_out: Vec<Crowd>,
    pub crowd_in: Vec<(u64, Crowd)>,
    /// Vehicle looks to send, and those that came (the newest few).
    pub looks_out: Vec<Look>,
    pub looks_in: Vec<Look>,
    /// What the host's crowd wears: to send (host), and as it came (guest, the newest few).
    pub crowd_outfits_out: Vec<CrowdOutfit>,
    pub crowd_outfits_in: Vec<CrowdOutfit>,
    /// What this game measured of itself, to send; the other's newest, and when it came.
    pub report_out: Option<crate::report::Report>,
    pub report_in: Option<(u64, crate::report::Report)>,
    /// Happenings to send until heard; those heard, with when they came and how old
    /// they were then (ms, by the sender's clock as worked out from its updates).
    pub happenings_out: Vec<crate::events::Event>,
    pub happenings_in: Vec<Heard>,
    pub connected: bool,
    pub peer_name: String,
    /// Rises at every connect and disconnect.
    pub epoch: u64,
    pub rtt_ms: Option<u32>,
    pub stats: Stats,
}

/// A happening of the other side's as it came.
#[derive(Debug, Clone, Copy)]
pub struct Heard {
    pub arrival_ms: u64,
    pub age_ms: u32,
    pub event: crate::events::Event,
}

/// The most happenings kept for the game to take (the oldest go first).
const HAPPENINGS_KEEP: usize = 64;

pub struct Net {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    local_addr: SocketAddr,
    started: Instant,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub struct NetConfig {
    pub role: Role,
    /// The address to bind (a host's port matters; a guest's may be 0).
    pub bind: SocketAddr,
    /// Guest: the host's address.
    pub host: Option<SocketAddr>,
    pub hello: Hello,
    /// Dead reckoning: the player and vehicle sent only when the other end's guess would be
    /// off, and the other player's copies guessed on the same way.
    pub reckon: bool,
}

/// The buffer the other player's (or vehicle's) updates go into: guessed on by dead
/// reckoning as its sender expects, or (without) run on from its speed for a moment.
fn remote_buffer(reckon: bool, kind: crate::reckon::Kind) -> Buffer {
    if reckon {
        Buffer::reckoning(crate::reckon::Policy::of(kind))
    } else {
        Buffer::predicting()
    }
}

/// The most vehicle looks kept for the game.
const LOOKS_KEEP: usize = 64;

/// The most crowd parts kept for the game (a second of a big crowd).
pub const CROWD_KEEP: usize = 64;

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn refusal(reason: u8) -> &'static str {
    match reason {
        REFUSE_BUILD => "the host runs another build of the game",
        REFUSE_BUSY => "the host already has a guest",
        _ => "refused",
    }
}

/// The receive buffer asked for: Windows gives a UDP socket 64 KB, which a burst of
/// crowd parts and looks can fill while the game holds the CPU (an 18% loss was seen
/// on a 4 ms LAN with the guest's game at 10 frames a second).
const RECEIVE_BUFFER: i32 = 4 << 20;

/// Asks for [`RECEIVE_BUFFER`]; what the socket has afterwards (0 if unknown).
#[cfg(windows)]
fn bigger_receive_buffer(socket: &UdpSocket) -> i32 {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_RCVBUF, SOL_SOCKET, getsockopt, setsockopt};
    let raw = socket.as_raw_socket() as usize;
    let size = RECEIVE_BUFFER;
    let (mut got, mut len) = (0i32, 4i32);
    // SAFETY: a live socket; each option is one i32, passed with its length.
    unsafe {
        setsockopt(raw, SOL_SOCKET, SO_RCVBUF, (&raw const size).cast(), 4);
        getsockopt(
            raw,
            SOL_SOCKET,
            SO_RCVBUF,
            (&raw mut got).cast(),
            &raw mut len,
        );
    }
    got
}

#[cfg(not(windows))]
fn bigger_receive_buffer(_socket: &UdpSocket) -> i32 {
    0
}

impl Net {
    /// Opens the socket and starts the thread.
    pub fn start(config: NetConfig) -> std::io::Result<Self> {
        Self::start_at(config, Instant::now())
    }

    /// No socket and no thread: co-op loaded and waiting for the menu (nothing is sent or
    /// heard; [`Shared`] stays as it was made). `started` is the clock's zero.
    pub fn idle(started: Instant) -> Self {
        let shared = Shared {
            remote: Buffer::predicting(),
            remote_vehicle: Buffer::predicting(),
            ..Shared::default()
        };
        let local_addr = SocketAddr::from(([0, 0, 0, 0], 0));
        Self {
            shared: Arc::new(Mutex::new(shared)),
            stop: Arc::new(AtomicBool::new(true)),
            local_addr,
            started,
            thread: None,
        }
    }

    /// Whether a socket is open (not [`Net::idle`]).
    pub fn running(&self) -> bool {
        self.thread.is_some()
    }

    /// The clock's zero: a new socket started with it keeps the times the game holds.
    pub fn started(&self) -> Instant {
        self.started
    }

    /// As [`Net::start`], on the clock of an earlier one (its [`Net::started`]).
    pub fn start_at(config: NetConfig, started: Instant) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(config.bind)?;
        // Never a receive timeout (SO_RCVTIMEO): on Windows a datagram that arrives as
        // the timed-out receive is cancelled is dropped, and with every core busy that
        // was 10 to 36% of them (seen on loopback, and as "lost" on a 4 ms LAN).
        socket.set_nonblocking(true)?;
        let rcvbuf = bigger_receive_buffer(&socket);
        tracing::info!(bytes = rcvbuf, "coop: socket receive buffer");
        let local_addr = socket.local_addr()?;
        let shared = Arc::new(Mutex::new(Shared {
            remote: remote_buffer(config.reckon, crate::reckon::Kind::Walker),
            remote_vehicle: remote_buffer(config.reckon, crate::reckon::Kind::Car),
            ..Shared::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() ^ d.as_secs() as u32);
        let mut session = Session::new(config.role, config.host, config.hello, seed);
        session.reckon = config.reckon;
        let thread = {
            let (shared, stop) = (shared.clone(), stop.clone());
            std::thread::Builder::new()
                .name("jaxe-coop-net".into())
                .spawn(move || run(socket, session, &shared, &stop, started))?
        };
        Ok(Self {
            shared,
            stop,
            local_addr,
            started,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn shared(&self) -> MutexGuard<'_, Shared> {
        lock(&self.shared)
    }

    /// Milliseconds on the clock the remote updates were stamped with on arrival.
    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Datagrams the socket refused to send (buffer full, no route).
pub static SEND_FAILED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn flush(socket: &UdpSocket, out: &mut Outbox) {
    for (to, data) in out.drain(..) {
        // A send that fails (no route yet, the peer's port closed) is a lost
        // datagram like any other.
        if socket.send_to(&data, to).is_err() {
            SEND_FAILED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Sleeps until `socket` has a datagram, `ms` at most.
#[cfg(windows)]
fn wait_readable(socket: &UdpSocket, ms: i32) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{POLLRDNORM, WSAPOLLFD, WSAPoll};
    let mut fd = WSAPOLLFD {
        fd: socket.as_raw_socket() as usize,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: one live socket, in an array of one.
    if unsafe { WSAPoll(&raw mut fd, 1, ms) } < 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(not(windows))]
fn wait_readable(_socket: &UdpSocket, _ms: i32) {
    std::thread::sleep(Duration::from_millis(2));
}

/// The net thread sleeps nearly always, and what it does when woken is late for
/// every frame it waits: above the game's threads, so that they cannot starve it.
#[cfg(windows)]
fn above_the_game() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: the calling thread's own priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

#[cfg(not(windows))]
fn above_the_game() {}

fn run(
    socket: UdpSocket,
    mut session: Session,
    shared: &Mutex<Shared>,
    stop: &AtomicBool,
    started: Instant,
) {
    above_the_game();
    // Room for a datagram longer than any of ours, so that it is received and counted as malformed.
    let mut buf = [0u8; MAX_DATAGRAM + 848];
    let mut out = Outbox::new();
    let mut events = Vec::new();
    let mut worlds = 0u64;
    while !stop.load(Ordering::Relaxed) {
        // Wait up to 5 ms for a datagram, then take every one that is there.
        wait_readable(&socket, 5);
        loop {
            match socket.recv_from(&mut buf) {
                Ok((len, from)) => {
                    let now = started.elapsed().as_millis() as u64;
                    session.on_datagram(now, from, &buf[..len], &mut out, &mut events);
                }
                // Windows reporting an earlier send's ICMP error: the next one is still there.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                // Nothing more.
                Err(_) => break,
            }
        }
        let now = started.elapsed().as_millis() as u64;
        let (local, world) = {
            let mut s = lock(shared);
            session.outfit = s.outfit_out;
            session.vehicle = s.vehicle_out;
            session.crowd = std::mem::take(&mut s.crowd_out);
            session.looks = std::mem::take(&mut s.looks_out);
            session.crowd_outfits = std::mem::take(&mut s.crowd_outfits_out);
            session.happenings = std::mem::take(&mut s.happenings_out);
            session.report = s.report_out;
            (s.local, s.world_out)
        };
        session.poll(now, local.as_ref(), world.as_ref(), &mut out, &mut events);
        flush(&socket, &mut out);
        let mut s = lock(shared);
        for event in events.drain(..) {
            match event {
                Event::Connected { name, session: id } => {
                    tracing::info!(name, session = format_args!("{id:#010x}"), peer = ?session.peer(), "coop: connected");
                    println!("coop           connected to {name}");
                    s.connected = true;
                    s.peer_name = name;
                    s.epoch += 1;
                    s.remote.clear();
                    s.world_in = None;
                    s.outfit_in = None;
                    s.remote_vehicle.clear();
                    s.vehicle_in = None;
                    s.crowd_in.clear();
                    s.looks_in.clear();
                    s.crowd_outfits_in.clear();
                    s.report_in = None;
                }
                Event::Disconnected { why } => {
                    tracing::info!(why, "coop: disconnected");
                    println!("coop           disconnected: {why}");
                    s.connected = false;
                    s.epoch += 1;
                    s.remote.clear();
                    s.world_in = None;
                    s.outfit_in = None;
                    s.remote_vehicle.clear();
                    s.vehicle_in = None;
                    s.crowd_in.clear();
                    s.looks_in.clear();
                    s.crowd_outfits_in.clear();
                    s.report_in = None;
                }
                Event::Refused { reason } => {
                    tracing::warn!(
                        reason = refusal(reason),
                        "coop: the host refused the connection"
                    );
                }
                Event::Player(state) => s.remote.push(now, state),
                Event::Outfit(outfit) => s.outfit_in = Some(outfit),
                Event::Vehicle(vehicle) => {
                    s.remote_vehicle
                        .push_tilted(now, vehicle.state, [vehicle.pitch, vehicle.roll]);
                    s.vehicle_in = Some(vehicle);
                }
                Event::Look(look) => {
                    if s.looks_in.len() >= LOOKS_KEEP {
                        s.looks_in.remove(0);
                    }
                    s.looks_in.push(*look);
                }
                Event::Report(report) => s.report_in = Some((now, *report)),
                Event::Happened(event) => {
                    // The player's updates give the sender's clock; its vehicle's when it drives.
                    let sender_now = s
                        .remote
                        .sender_now(now)
                        .or_else(|| s.remote_vehicle.sender_now(now));
                    let age_ms = sender_now.map_or(0, |n| crate::events::age_ms(n, event.t_ms));
                    if s.happenings_in.len() >= HAPPENINGS_KEEP {
                        s.happenings_in.remove(0);
                    }
                    s.happenings_in.push(Heard {
                        arrival_ms: now,
                        age_ms,
                        event,
                    });
                }
                Event::CrowdOutfit(o) => {
                    if s.crowd_outfits_in.len() >= LOOKS_KEEP {
                        s.crowd_outfits_in.remove(0);
                    }
                    s.crowd_outfits_in.push(*o);
                }
                Event::Crowd(crowd) => {
                    if s.crowd_in.len() >= CROWD_KEEP {
                        s.crowd_in.remove(0);
                    }
                    s.crowd_in.push((now, *crowd));
                }
                Event::World(world) => {
                    worlds += 1;
                    s.world_in = Some((worlds, world));
                }
            }
        }
        s.rtt_ms = session.rtt_ms;
        s.stats = session.stats;
    }
    session.bye(&mut out);
    flush(&socket, &mut out);
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILD: u64 = 0xb99f_876b_74d4_a77f;

    /// Loopback only: no firewall prompt, nothing leaves the machine.
    fn loopback(port: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], port))
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pair() -> (Net, Net) {
        let host = Net::start(NetConfig {
            role: Role::Host,
            bind: loopback(0),
            host: None,
            hello: Hello::new(BUILD, "host"),
            reckon: false,
        })
        .expect("host socket");
        let guest = Net::start(NetConfig {
            role: Role::Guest,
            bind: loopback(0),
            host: Some(host.local_addr()),
            hello: Hello::new(BUILD, "guest"),
            reckon: false,
        })
        .expect("guest socket");
        (host, guest)
    }

    #[test]
    fn two_sockets_on_loopback_connect_and_see_each_other() {
        let (host, guest) = pair();
        assert!(host.local_addr().ip().is_loopback() && guest.local_addr().ip().is_loopback());
        wait("the connection", || {
            host.shared().connected && guest.shared().connected
        });
        assert_eq!(host.shared().peer_name, "guest");
        assert_eq!(guest.shared().peer_name, "host");

        let start = Instant::now();
        wait("each side's copy of the other", || {
            let t = start.elapsed().as_millis() as u32;
            host.shared().local = Some(PlayerState {
                t_ms: t,
                pos: [100.0, 0.0, 0.0],
                model: 7,
                ..Default::default()
            });
            host.shared().world_out = Some(WorldState {
                hour: 21,
                minute: 30,
                ..Default::default()
            });
            guest.shared().local = Some(PlayerState {
                t_ms: t,
                pos: [200.0, 0.0, 0.0],
                model: 9,
                ..Default::default()
            });
            let host_sees = host
                .shared()
                .remote
                .sample(host.now_ms())
                .is_some_and(|s| s.pos[0] == 200.0 && s.latest.model == 9);
            let guest_sees = guest
                .shared()
                .remote
                .sample(guest.now_ms())
                .is_some_and(|s| s.pos[0] == 100.0 && s.latest.model == 7);
            let world = guest
                .shared()
                .world_in
                .is_some_and(|(_, w)| w.hour == 21 && w.minute == 30);
            host_sees && guest_sees && world
        });
        wait("a round trip time", || {
            host.shared().rtt_ms.is_some() && guest.shared().rtt_ms.is_some()
        });
        assert!(host.shared().world_in.is_none());
        assert_eq!(host.shared().stats.malformed, 0);
    }

    /// With every core busy (as the game keeps them), nothing sent on loopback may go
    /// missing. Run alone: `cargo test -p jaxe-coop -- --ignored busy`.
    #[test]
    #[ignore = "loads every core for 4 s"]
    fn nothing_is_lost_while_every_core_is_busy() {
        let (host, guest) = pair();
        wait("the connection", || {
            host.shared().connected && guest.shared().connected
        });
        let stop = Arc::new(AtomicBool::new(false));
        let cores = std::thread::available_parallelism().map_or(8, |n| n.get());
        let busy: Vec<_> = (0..cores * 2)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut x = 1u64;
                    while !stop.load(Ordering::Relaxed) {
                        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                        std::hint::black_box(x);
                    }
                })
            })
            .collect();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            let t = start.elapsed().as_millis() as u32;
            host.shared().local = Some(PlayerState {
                t_ms: t,
                model: 7,
                ..Default::default()
            });
            guest.shared().local = Some(PlayerState {
                t_ms: t,
                model: 9,
                ..Default::default()
            });
            std::thread::sleep(Duration::from_millis(3));
        }
        stop.store(true, Ordering::Relaxed);
        for b in busy {
            let _ = b.join();
        }
        let (h, g) = (host.shared().stats, guest.shared().stats);
        println!(
            "host: received {} lost {} late {}; guest: received {} lost {} late {}",
            h.received, h.lost, h.late, g.received, g.lost, g.late
        );
        assert!(h.received > 60 && g.received > 60);
        assert_eq!((h.lost, g.lost), (0, 0));
    }

    #[test]
    fn a_guest_that_leaves_is_noticed_at_once() {
        let (host, guest) = pair();
        wait("the connection", || {
            host.shared().connected && guest.shared().connected
        });
        let epoch = host.shared().epoch;
        drop(guest); // sends BYE
        wait("the host to see it leave", || !host.shared().connected);
        assert!(host.shared().epoch > epoch);
        assert!(host.shared().remote.is_empty());
    }

    #[test]
    fn junk_on_the_port_changes_nothing() {
        let (host, guest) = pair();
        wait("the connection", || {
            host.shared().connected && guest.shared().connected
        });
        let stranger = UdpSocket::bind(loopback(0)).expect("socket");
        for junk in [&b"x"[..], &[0u8; 64][..], &[0xFFu8; 1300][..]] {
            stranger.send_to(junk, host.local_addr()).expect("send");
        }
        wait("the junk to be counted", || {
            host.shared().stats.malformed >= 3
        });
        assert!(host.shared().connected);
    }
}
