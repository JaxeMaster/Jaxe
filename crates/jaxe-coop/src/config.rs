//! Co-op's settings, from the environment (the co-op launch scripts set them), else
//! from co-op's own `settings.ini` ([`crate::control::Settings`]), else the defaults.
//! Everything is off without `JAXE_COOP=1` or a `start` in that file.
//!
//! | variable | values | default |
//! |---|---|---|
//! | `JAXE_COOP` | `1`/`on`; `standby` (loaded, no socket until the menu hosts or joins) | off, or `start` of [`crate::control`]'s `settings.ini` |
//! | `JAXE_COOP_ROLE` | `host`, `guest` | `host` |
//! | `JAXE_COOP_PEER` | the host's `address[:port]` (guest) | none |
//! | `JAXE_COOP_PORT` | the host's UDP port | 7790 |
//! | `JAXE_COOP_BIND` | the local address to bind | `0.0.0.0`; `127.0.0.1` for a guest of a loopback host |
//! | `JAXE_COOP_NAME` | up to 16 bytes | `player` |
//! | `JAXE_COOP_GHOST` | `on`, `off` (off: nothing is created in the world) | `on` |
//! | `JAXE_COOP_PUPPET` | `task` (walks and runs there, placed only when over 3 m off), `warp` (placed every frame, no walk cycle) | `task` |
//! | `JAXE_COOP_TIME` | `on`, `off`: the guest takes the host's clock | `on` |
//! | `JAXE_COOP_ADOPT` | `on`, `off`: the guest's own people on foot and empty vehicles are kept as copies to use, not removed (needs the pool) | `off` |
//! | `JAXE_COOP_RECKON` | `on`, `off`: dead reckoning: the crowd, the player and their vehicle are sent only when the other end's guess of where they are (run on from the last one sent) is off, or now and then | `on` |
//! | `JAXE_COOP_FOLLOW` | `on`, `off`: the guest follows the host's missions: held still (the status says why) while the host's screen is faded out, a cutscene plays or a character switch runs, then put beside the host if more than 60 m away; also when the host jumps more than 200 m at once | `on` |
//! | `JAXE_COOP_OWN` | `on`, `off`: crowd ownership by zone: each player sends the crowd within 60 m of them (the host's where both are), shows the other's and removes its own game's in the other's zone (not tried on two PCs yet) | `off` |
//! | `JAXE_COOP_BLIPS` | `on`, `off`: the other player as a dot on the minimap and the pause map | `on` |
//! | `JAXE_COOP_POOL` | `on`, `off`: crowd copies no longer needed are kept for the next of their model; off since the game crashed within minutes with it on (2026-12-06) | `off` |
//! | `JAXE_COOP_CROWD` | `on`, `off`: the guest's own crowd gives way to the host's when the players are near | `on` |
//! | `JAXE_COOP_WEATHER` | `type`, `state`, `off`: the guest takes the host's weather (`state`: both weathers and the blend) | `state` |
//! | `JAXE_COOP_DIR` | folder of `addresses.tsv` (and `natives.tsv`, for the debug port) | `coop\` in the package |
//! | `JAXE_COOP_TRACE` | names of `natives.tsv`, comma separated (eight at most): the title's own calls of them are logged | off |
//! | `JAXE_COOP_DEBUG` | `1` (port 7791) or a port: the command port of [`crate::debug`], loopback only; with it the player is put in the debug zone and gets no wanted level | off |

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};

use crate::session::Role;

pub const DEFAULT_PORT: u16 = 7790;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Puppet {
    Warp,
    Task,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weather {
    Off,
    /// The host's main weather type, set with `SET_WEATHER_TYPE`.
    Type,
    /// The host's two types and their blend, set with `SET_CURR_WEATHER_STATE`.
    State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub role: Role,
    /// Guest: the host's address.
    pub host: Option<SocketAddr>,
    pub bind: SocketAddr,
    pub name: String,
    pub ghost: bool,
    pub puppet: Puppet,
    pub time: bool,
    pub pool: bool,
    /// The host sends a crowd entry only when the guest's guess of it is off (dead reckoning).
    pub reckon: bool,
    /// The other player shown on the minimap and the pause map.
    pub blips: bool,
    /// The guest follows the host through its missions: held still while the host's screen is
    /// faded or in a cutscene, and put beside the host afterwards (and when the host jumps far).
    pub follow: bool,
    /// Crowd ownership by zone: each player sends the crowd nearest them (the host where both
    /// are near), shows the other's, and removes its own game's people and cars in the other's
    /// zone. Off: the host sends all of it and the guest shows only that.
    pub own: bool,
    pub adopt: bool,
    pub weather: Weather,
    /// Guest: the host's crowd shown in place of its own when near (the menu can turn it off).
    pub crowd: bool,
    /// What the host's people (and each player) say, said again by their copies on the other
    /// side (`speech.rs`). Off until seen to work in game.
    pub speech: bool,
}

pub fn switch(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "on" | "true" | "yes"
    )
}

fn switch_or(value: Option<&str>, default: bool) -> bool {
    match value.map(str::trim) {
        None | Some("") => default,
        Some(v) => switch(v),
    }
}

/// `address[:port]` (an IPv6 address with a port in brackets), resolved.
pub(crate) fn peer(text: &str, default_port: u16) -> Result<SocketAddr, String> {
    let text = text.trim();
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, default_port));
    }
    let with_port = if text.contains(':') {
        text.to_owned()
    } else {
        format!("{text}:{default_port}")
    };
    with_port
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| found.next())
        .ok_or_else(|| format!("JAXE_COOP_PEER: {text:?} is not an address"))
}

impl Config {
    /// The settings `get` holds (a lookup by variable name), or why they
    /// cannot be used.
    pub fn from(get: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let text = |name: &str| {
            get(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let port = match text("JAXE_COOP_PORT") {
            Some(v) => v
                .parse::<u16>()
                .ok()
                .filter(|&p| p != 0)
                .ok_or(format!("JAXE_COOP_PORT: {v:?} is not a port"))?,
            None => DEFAULT_PORT,
        };
        let role = match text("JAXE_COOP_ROLE")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("host") => Role::Host,
            Some("guest") => Role::Guest,
            Some(other) => {
                return Err(format!(
                    "JAXE_COOP_ROLE: {other:?} is neither host nor guest"
                ));
            }
        };
        let host = match (role, text("JAXE_COOP_PEER")) {
            (Role::Guest, Some(v)) => Some(peer(&v, port)?),
            (Role::Guest, None) => {
                return Err("JAXE_COOP_PEER: a guest needs the host's address".into());
            }
            (Role::Host, _) => None,
        };
        let bind_ip = match text("JAXE_COOP_BIND") {
            Some(v) => v
                .parse::<IpAddr>()
                .map_err(|_| format!("JAXE_COOP_BIND: {v:?} is not an address"))?,
            None => match host {
                Some(h) if h.ip().is_loopback() => h.ip(),
                Some(SocketAddr::V6(_)) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
                _ => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            },
        };
        // The host's port is the one guests are told; a guest's can be any.
        let bind = SocketAddr::new(bind_ip, if role == Role::Host { port } else { 0 });
        let puppet = match text("JAXE_COOP_PUPPET")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("task") => Puppet::Task,
            Some("warp") => Puppet::Warp,
            Some(other) => {
                return Err(format!(
                    "JAXE_COOP_PUPPET: {other:?} is neither warp nor task"
                ));
            }
        };
        let weather = match text("JAXE_COOP_WEATHER")
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            // State by default: with type, the guest's own cycle blended on to its next
            // weather and was set back every 10 s (seen: 73 sets in 12 minutes); the
            // whole state (both weathers and the blend) holds (seen in the game).
            Some("type") => Weather::Type,
            None | Some("state" | "on") => Weather::State,
            Some("off") => Weather::Off,
            Some(other) => {
                return Err(format!(
                    "JAXE_COOP_WEATHER: {other:?} is not type, state or off"
                ));
            }
        };
        Ok(Self {
            role,
            host,
            bind,
            name: shown_name(role, text("JAXE_COOP_NAME").as_deref().unwrap_or("")),
            ghost: switch_or(text("JAXE_COOP_GHOST").as_deref(), true),
            puppet,
            time: switch_or(text("JAXE_COOP_TIME").as_deref(), true),
            pool: switch_or(text("JAXE_COOP_POOL").as_deref(), false),
            reckon: switch_or(text("JAXE_COOP_RECKON").as_deref(), true),
            blips: switch_or(text("JAXE_COOP_BLIPS").as_deref(), true),
            follow: switch_or(text("JAXE_COOP_FOLLOW").as_deref(), true),
            own: switch_or(text("JAXE_COOP_OWN").as_deref(), false),
            adopt: switch_or(text("JAXE_COOP_ADOPT").as_deref(), false),
            weather,
            crowd: switch_or(text("JAXE_COOP_CROWD").as_deref(), true),
            speech: switch_or(text("JAXE_COOP_SPEECH").as_deref(), false),
        })
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from(&|name| std::env::var(name).ok())
    }
}

/// The name the other player sees: the one given, or (none, or the default `player`) an
/// anonymous one by role, `Player 1` for the host and `Player 2` for the guest
/// (never the PC's own name).
pub fn shown_name(role: Role, name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("player") {
        match role {
            Role::Host => "Player 1".into(),
            Role::Guest => "Player 2".into(),
        }
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(vars: &[(&str, &str)]) -> Result<Config, String> {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from(&|name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
    }

    #[test]
    fn nothing_set_is_a_host_on_the_default_port() {
        let c = config(&[]).unwrap();
        assert_eq!(c.role, Role::Host);
        assert_eq!(c.bind, "0.0.0.0:7790".parse().unwrap());
        assert_eq!(
            (c.host, c.ghost, c.puppet, c.time, c.weather),
            (None, true, Puppet::Task, true, Weather::State)
        );
        assert_eq!(c.name, "Player 1");
    }

    #[test]
    fn players_are_anonymous_by_role_unless_named() {
        assert_eq!(shown_name(Role::Guest, ""), "Player 2");
        assert_eq!(shown_name(Role::Host, " player "), "Player 1");
        assert_eq!(shown_name(Role::Guest, "Sam"), "Sam");
    }

    #[test]
    fn a_guest_needs_the_hosts_address() {
        assert!(
            config(&[("JAXE_COOP_ROLE", "guest")])
                .unwrap_err()
                .contains("JAXE_COOP_PEER")
        );
        let c = config(&[
            ("JAXE_COOP_ROLE", "Guest"),
            ("JAXE_COOP_PEER", "203.0.113.9"),
        ])
        .unwrap();
        assert_eq!(c.host, Some("203.0.113.9:7790".parse().unwrap()));
        assert_eq!(c.bind, "0.0.0.0:0".parse().unwrap());
        let c = config(&[
            ("JAXE_COOP_ROLE", "guest"),
            ("JAXE_COOP_PEER", "203.0.113.9:9000"),
            ("JAXE_COOP_PORT", "8000"),
        ])
        .unwrap();
        assert_eq!(c.host, Some("203.0.113.9:9000".parse().unwrap()));
        let c = config(&[
            ("JAXE_COOP_ROLE", "guest"),
            ("JAXE_COOP_PEER", "[2001:db8::1]:9000"),
        ])
        .unwrap();
        assert_eq!(c.bind, "[::]:0".parse().unwrap());
    }

    #[test]
    fn a_guest_of_a_loopback_host_binds_loopback() {
        let c = config(&[
            ("JAXE_COOP_ROLE", "guest"),
            ("JAXE_COOP_PEER", "127.0.0.1"),
            ("JAXE_COOP_PORT", "7791"),
        ])
        .unwrap();
        assert_eq!(c.host, Some("127.0.0.1:7791".parse().unwrap()));
        assert_eq!(c.bind, "127.0.0.1:0".parse().unwrap());
    }

    #[test]
    fn the_rest_is_read_and_checked() {
        let c = config(&[
            ("JAXE_COOP_BIND", "127.0.0.1"),
            ("JAXE_COOP_PORT", "7800"),
            ("JAXE_COOP_NAME", " Ann "),
            ("JAXE_COOP_GHOST", "off"),
            ("JAXE_COOP_PUPPET", "warp"),
            ("JAXE_COOP_TIME", "0"),
            ("JAXE_COOP_WEATHER", "state"),
        ])
        .unwrap();
        assert_eq!(c.bind, "127.0.0.1:7800".parse().unwrap());
        assert_eq!(
            (c.name.as_str(), c.ghost, c.puppet, c.time, c.weather),
            ("Ann", false, Puppet::Warp, false, Weather::State)
        );
        for (name, value) in [
            ("JAXE_COOP_ROLE", "server"),
            ("JAXE_COOP_PORT", "0"),
            ("JAXE_COOP_PORT", "70000"),
            ("JAXE_COOP_BIND", "here"),
            ("JAXE_COOP_PUPPET", "fly"),
            ("JAXE_COOP_WEATHER", "sunny"),
        ] {
            assert!(
                config(&[(name, value)]).unwrap_err().starts_with(name),
                "{name}={value}"
            );
        }
        assert!(switch("ON") && switch("1") && !switch("") && !switch("off"));
    }
}
