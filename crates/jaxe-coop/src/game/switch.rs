//! Co-op turned on and off while the game runs, for [`crate::control`]'s commands.
//!
//! Everything here runs on the game's thread, inside the tick: the menu's thread only
//! queues. A child module of `game` so that it reaches `Game`'s fields without the
//! parent file growing: `game.rs` calls [`Game::control_step`] at the top of each tick and
//! [`open_net`] once at install, and nothing else.
//!
//! **Off** is a few frames, not one call:
//! 1. The socket is closed at once (the other side hears the bye), the other player's ped
//!    and vehicle, every crowd copy and the pool deleted, the density multipliers given
//!    back as they were found, a held weather handed back to the game, the debug port's
//!    peds removed.
//! 2. Creations still running cannot be let go (that corrupts the script heap): each is
//!    polled until it comes and is deleted then, as the crowd's orphans always were;
//!    dressings under way are polled to their end. After [`SPAWN_FRAMES`] what is left is
//!    left held, as `ghost_step` does.
//! 3. Standby: the tick does nothing more until Host or Join.

use super::*;
use crate::control::{self, Command, Live, Phase, Set};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// A reload asked (the debug port's `reload`): taken at the next control step.
pub(super) static RELOAD_ASKED: AtomicBool = AtomicBool::new(false);
/// The DLL a reload asked for ("" the usual one) and who asked.
pub(super) static RELOAD_FROM: std::sync::Mutex<(String, String)> =
    std::sync::Mutex::new((String::new(), String::new()));

/// Hands over to the program for a reload: no tick runs after this, and the next
/// instance starts with `resume`.
fn reload_now(resume: String) {
    tracing::info!(resume, "coop: world tidied: reloading");
    crate::entry::begin_reload(resume);
    let (path, by) = std::mem::take(&mut *RELOAD_FROM.lock().unwrap_or_else(|e| e.into_inner()));
    if !crate::host::reload(&path, &by) {
        tracing::error!("coop: the program cannot reload co-op");
    }
}

/// The build sent in the hello, kept for a socket opened later.
static BUILD: AtomicU64 = AtomicU64::new(0);

/// What the turning on and off keeps between ticks (the game's thread alone uses it).
struct Run {
    /// A socket open (not standby).
    active: bool,
    /// Frames into stopping, and what to start once stopped (Host or Join while on).
    stopping: Option<u32>,
    then: Option<Command>,
    was_connected: bool,
    phase: Phase,
    since: Instant,
    published: Instant,
    /// Bytes sent and received at the last publish.
    bytes: (u64, u64),
    /// A reload once stopped: the command that starts co-op again as it was ("" none).
    reload: Option<String>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

/// How often the state is said when it does not change.
const PUBLISH_MS: u128 = 500;

/// The socket at install: none in standby (`JAXE_COOP=standby` or `start=standby`).
pub(super) fn open_net(config: &Config, build: u64) -> Result<Net, String> {
    BUILD.store(build, Ordering::Relaxed);
    if crate::standby() {
        return Ok(Net::idle(Instant::now()));
    }
    Net::start(NetConfig {
        role: config.role,
        bind: config.bind,
        host: config.host,
        hello: Hello::new(build, &config.name),
        reckon: config.reckon,
    })
    .map_err(|e| format!("UDP socket on {}: {e}", config.bind))
}

/// The address to bind for a role (as [`crate::config::Config::from`] chooses it).
fn bind_for(role: Role, host: Option<SocketAddr>, port: u16) -> SocketAddr {
    match (role, host) {
        (Role::Host, _) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
        (Role::Guest, Some(h)) if h.ip().is_loopback() => SocketAddr::new(h.ip(), 0),
        (Role::Guest, Some(SocketAddr::V6(_))) => {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        }
        (Role::Guest, _) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
    }
}

impl Game {
    /// Takes the menu's commands, steps a stop under way, says what co-op is doing.
    /// Whether the rest of the tick runs (not while stopped or stopping).
    ///
    /// # Safety
    /// As [`Game::tick`].
    pub(super) unsafe fn control_step(&mut self) -> bool {
        let mut run = RUN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| Run {
                active: self.net.running(),
                stopping: None,
                then: None,
                was_connected: false,
                phase: Phase::Standby,
                since: Instant::now(),
                published: Instant::now(),
                bytes: (0, 0),
                reload: None,
            });
        // SAFETY (the whole body): as `tick`.
        unsafe {
            for cmd in control::take() {
                self.apply(&mut run, cmd);
            }
            if RELOAD_ASKED.swap(false, Ordering::AcqRel) && run.reload.is_none() {
                let resume = if run.active {
                    self.resume_line()
                } else {
                    String::new()
                };
                tracing::info!(resume, "coop: reload asked: tidying the world first");
                run.then = None;
                if run.active {
                    self.stop_begin(&mut run);
                    run.reload = Some(resume);
                } else if run.stopping.is_some() {
                    run.reload = Some(resume);
                } else {
                    self.release_cam();
                    self.blips_clear();
                    reload_now(resume);
                }
            }
            if let Some(frames) = run.stopping {
                self.stop_step(&mut run, frames);
            }
            if !run.active && self.debug.is_some() {
                self.debug_step(); // the debug port answers in standby too
            }
        }
        self.publish_live(&mut run);
        let go = run.active && run.stopping.is_none();
        *RUN.lock().unwrap_or_else(|e| e.into_inner()) = Some(run);
        go
    }

    unsafe fn apply(&mut self, run: &mut Run, cmd: Command) {
        tracing::info!(?cmd, "coop: menu");
        // SAFETY (the whole body): as `tick`.
        unsafe {
            match cmd {
                Command::Off => {
                    run.then = None;
                    if run.active {
                        self.stop_begin(run);
                    }
                }
                Command::Host { .. } | Command::Join { .. } | Command::Retry => {
                    if run.active {
                        run.then = Some(cmd);
                        self.stop_begin(run);
                    } else if run.stopping.is_some() {
                        run.then = Some(cmd);
                    } else {
                        self.start(run, cmd);
                    }
                }
                Command::Set(set) => self.set(set),
                Command::Forget => {}
                Command::Meet => self.meet = true,
                Command::Open => {}
            }
        }
    }

    unsafe fn set(&mut self, set: Set) {
        match set {
            Set::Crowd(on) => self.config.crowd = on,
            Set::Time(on) => self.config.time = on,
            Set::Weather(w) => self.config.weather = w,
            Set::Puppet(p) => self.config.puppet = p,
            Set::Ghost(on) => {
                self.config.ghost = on;
                if on {
                    if matches!(self.ghost, Ghost::Off) {
                        self.ghost = Ghost::Absent { retry_ms: 0 };
                    }
                } else {
                    // SAFETY: as `tick`.
                    unsafe {
                        self.unseat();
                        self.ghost_remove(Ghost::Off);
                    }
                }
            }
            _ => {}
        }
    }

    /// Removes the other player's ped (a creation under way: when it comes), leaving `next`.
    unsafe fn ghost_remove(&mut self, next: Ghost) {
        match std::mem::replace(&mut self.ghost, next) {
            // SAFETY: as `tick`.
            Ghost::Live { entity, .. } => unsafe { self.delete(entity) },
            Ghost::Pending { holder, .. } => self.crowd_orphans.push((holder, false)),
            _ => {}
        }
    }

    unsafe fn start(&mut self, run: &mut Run, cmd: Command) {
        let settings = control::settings();
        let (role, host, port) = match cmd {
            Command::Host { port } => (Role::Host, None, port.unwrap_or(settings.port)),
            Command::Join { addr, .. } => (Role::Guest, Some(addr), 0),
            _ => return, // Retry is resolved to a Join by `control::command`
        };
        let bind = bind_for(role, host, port);
        self.config.name = crate::config::shown_name(role, &settings.name);
        let hello = Hello::new(BUILD.load(Ordering::Relaxed), &self.config.name);
        match Net::start_at(
            NetConfig {
                role,
                bind,
                host,
                hello,
                reckon: self.config.reckon,
            },
            self.net.started(),
        ) {
            Ok(net) => {
                tracing::info!(?role, ?host, local = %net.local_addr(), "coop: started from the menu");
                self.net = net;
                (self.config.role, self.config.host, self.config.bind) = (role, host, bind);
                self.peer_name.clear();
                if self.config.ghost && matches!(self.ghost, Ghost::Off) {
                    self.ghost = Ghost::Absent { retry_ms: 0 };
                }
                run.active = true;
                run.was_connected = false;
            }
            Err(e) => control::fail(format!("could not open UDP {bind}: {e}")),
        }
    }

    /// Closes the socket and removes everything co-op made that can go now.
    unsafe fn stop_begin(&mut self, run: &mut Run) {
        tracing::info!("coop: turning off from the menu");
        // The socket first: dropping it sends the bye and ends its thread.
        self.net = Net::idle(self.net.started());
        run.active = false;
        run.stopping = Some(0);
        // SAFETY (the whole body): as `tick`.
        unsafe {
            self.unseat();
            let next = if self.config.ghost {
                Ghost::Absent { retry_ms: 0 }
            } else {
                Ghost::Off
            };
            self.ghost_remove(next);
            self.blips_clear();
            match std::mem::replace(&mut self.car, Car::Absent { retry_ms: 0 }) {
                Car::Live { entity, .. } => self.delete_vehicle(entity),
                Car::Pending { holder, .. } => self.crowd_orphans.push((holder, true)),
                Car::Absent { .. } => {}
            }
            self.seated = None;
            self.car_park = None;
            self.car_look = None;
            self.car_look_applied = None;
            self.outfit_worn = None;
            let ids: Vec<u16> = self.copies.keys().copied().collect();
            let copies = ids.len();
            for id in ids {
                self.crowd_remove(id);
            }
            for rest in self.pool.drain() {
                self.rest_delete(rest);
            }
            for (entity, _) in std::mem::take(&mut self.extras) {
                self.delete(entity);
            }
            for (holder, ..) in std::mem::take(&mut self.extra_pending) {
                self.crowd_orphans.push((holder, false));
            }
            if self.crowd_quiet || self.quiet {
                self.crowd_back();
            }
            if self.weather_set.take().is_some() {
                // The host's weather was held: the game's own again.
                self.call(Native::CLEAR_WEATHER_TYPE_PERSIST, Args::new());
            }
            tracing::info!(
                copies,
                pending = self.crowd_orphans.len(),
                "coop: copies removed, the crowd given back"
            );
        }
        self.crowd_quiet = false;
        self.quiet = false;
        self.crowd_sharing = false;
        self.heards.clear();
        self.crowd_ids.clear();
        self.crowd_kept.clear();
        self.crowd_looks.clear();
        self.crowd_outfits.clear();
        self.crowd_unheard.clear();
        self.crowd_look_sent.clear();
        self.crowd_outfit_sent.clear();
        self.peer_name.clear();
        // The next socket counts its connections and worlds from 0 again.
        self.epoch = 0;
        self.world_seen = 0;
        self.host_clock.clear();
        self.own_look_sent = (0, 0);
        crate::ui::set_status(None);
        crate::ui::set_tag(None);
    }

    /// Polls what was still being made or dressed when co-op went off; standby once none is left.
    unsafe fn stop_step(&mut self, run: &mut Run, frames: u32) {
        // SAFETY (the whole body): as `tick`.
        unsafe {
            self.crowd_orphans_step();
            if let Some(dress) = self.dress.take()
                && let DressPoll::Going(dress) = self.dress_poll(dress, false)
            {
                self.dress = Some(dress);
            }
            if let Some((id, dress)) = self.crowd_dress.take()
                && let DressPoll::Going(dress) = self.dress_poll(dress, false)
            {
                self.crowd_dress = Some((id, dress));
            }
        }
        let left = self.left();
        if left > 0 && frames < SPAWN_FRAMES {
            run.stopping = Some(frames + 1);
            return;
        }
        if left > 0 {
            // Still running: left held, never let go (as `ghost_step` does).
            for (holder, _) in std::mem::take(&mut self.crowd_orphans) {
                std::mem::forget(holder);
            }
            tracing::warn!(
                left,
                "coop: creations still running when co-op went off: left held"
            );
        }
        run.stopping = None;
        tracing::info!(frames, "coop: off; standby");
        if let Some(resume) = run.reload.take() {
            // SAFETY: as `tick`.
            unsafe { self.release_cam() };
            reload_now(resume);
            return;
        }
        if let Some(cmd) = run.then.take() {
            // SAFETY: as `tick`.
            unsafe { self.start(run, cmd) };
        }
    }

    /// The command that starts co-op again as it runs now (after a reload).
    fn resume_line(&self) -> String {
        match (self.config.role, self.config.host) {
            (Role::Guest, Some(host)) => format!("join {host}"),
            (Role::Guest, None) => String::new(),
            (Role::Host, _) => format!("host {}", self.net.local_addr().port()),
        }
    }

    /// Creations and dressings still under way.
    fn left(&self) -> u32 {
        (self.crowd_orphans.len()
            + usize::from(self.dress.is_some())
            + usize::from(self.crowd_dress.is_some())) as u32
    }

    fn publish_live(&mut self, run: &mut Run) {
        let (connected, rtt_ms, stats, peer) = {
            let shared = self.net.shared();
            (
                shared.connected,
                shared.rtt_ms,
                shared.stats,
                shared.peer_name.clone(),
            )
        };
        run.was_connected |= connected;
        let role = run.active.then_some(self.config.role);
        let phase = control::phase(role, run.stopping.is_some(), connected, run.was_connected);
        if phase != run.phase {
            run.phase = phase;
            run.since = Instant::now();
        } else if run.published.elapsed().as_millis() < PUBLISH_MS {
            return;
        }
        let seconds = run.published.elapsed().as_secs_f32().max(0.001);
        let kbps = |now: u64, was: u64| now.saturating_sub(was) as f32 * 8.0 / 1000.0 / seconds;
        let (kbps_out, kbps_in) = (
            kbps(stats.bytes_sent, run.bytes.0),
            kbps(stats.bytes_received, run.bytes.1),
        );
        run.bytes = (stats.bytes_sent, stats.bytes_received);
        run.published = Instant::now();
        control::publish(Live {
            phase,
            role,
            local: self.net.running().then(|| self.net.local_addr()),
            host: if self.config.role == Role::Guest {
                self.config.host
            } else {
                None
            },
            peer,
            for_s: run.since.elapsed().as_secs(),
            rtt_ms: rtt_ms.filter(|_| connected),
            kbps_in,
            kbps_out,
            sent: stats.sent,
            received: stats.received,
            lost: stats.lost,
            late: stats.late,
            resent: stats.reliable_resent,
            waiting: stats.reliable_waiting,
            by_type: stats.by_type(),
            left: self.left() + self.copies.len() as u32 + self.pool.len() as u32,
            copies: self.copies.len() as u32,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_role_binds_where_config_would() {
        assert_eq!(
            bind_for(Role::Host, None, 7800),
            "0.0.0.0:7800".parse().unwrap()
        );
        assert_eq!(
            bind_for(Role::Guest, Some("127.0.0.1:7790".parse().unwrap()), 0),
            "127.0.0.1:0".parse().unwrap()
        );
        assert_eq!(
            bind_for(Role::Guest, Some("[2001:db8::1]:7790".parse().unwrap()), 0),
            "[::]:0".parse().unwrap()
        );
        assert_eq!(
            bind_for(Role::Guest, Some("203.0.113.9:7790".parse().unwrap()), 0),
            "0.0.0.0:0".parse().unwrap()
        );
    }
}
