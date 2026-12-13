//! A stand-in second player, for tests with one game: it speaks co-op's
//! protocol and walks a circle around the game's player, with that player's
//! model. Loopback unless told otherwise.
//!
//! `coop-peer [host|guest] [--peer ADDR[:PORT]] [--bind IP] [--port N]
//!            [--radius M] [--speed M/S] [--clock HH:MM] [--weather HEX] [--scene]
//!            [--seconds N] [--build HEX] [--model HEX] [--record FILE] [--replay FILE]
//!            [--traffic N]`
//! `coop-peer cmd [--port N] LINE...` sends one line to the game's debug port
//! (`JAXE_COOP_DEBUG`) and prints the answer.
//!
//! As `guest` (the default) it joins the game hosting on 127.0.0.1:7790. As
//! `host` it waits on 127.0.0.1:7790 for the game to join, and sends the
//! clock and weather given.
//!
//! `--record FILE` (guest): writes what the host sends of its world as it comes:
//! crowd, vehicle looks, crowd outfits, clock and weather. `--replay FILE` (host):
//! sends a recording, at its own pace, over and over, as if it were this host's
//! (records: arrival ms u64, length u16, the datagram). Once the game is in the
//! world it is put among the recorded crowd (`tp` on its debug port, `--debug-port`).
//!
//! Once a second it says what it measures of itself, as a game does, so the game's
//! checks run against it (`coop: checks:` in the game's log and numbers file).

use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use jaxe_coop::config::DEFAULT_PORT;
use jaxe_coop::net::{Net, NetConfig};
use jaxe_coop::proto::{
    Body, CarInput, Hello, MOVE_RUN, MOVE_SPRINT, MOVE_VEHICLE, MOVE_WALK, Packet, PlayerState,
    VehicleState, WorldState,
};
use jaxe_coop::report::{F, Report};
use jaxe_coop::session::Role;

/// Build 1.0.2.1's hash, as the game's side sends it.
const BUILD: u64 = 0xb99f_876b_74d4_a77f;

fn main() {
    if let Err(why) = run() {
        eprintln!("coop-peer: {why}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().is_some_and(|w| w == "cmd") {
        // `coop-peer cmd [--port N] line...`: one line to the game's debug port.
        let (port, line) = match words.get(1).map(String::as_str) {
            Some("--port") => (
                words
                    .get(2)
                    .and_then(|p| p.parse().ok())
                    .ok_or("--port: not a port")?,
                &words[3.min(words.len())..],
            ),
            _ => (jaxe_coop::debug::DEFAULT_PORT, &words[1..]),
        };
        println!(
            "{}",
            jaxe_coop::debug::ask(port, &line.join(" "))
                .map_err(|e| format!("debug port {port}: {e}"))?
        );
        return Ok(());
    }
    if words.first().is_some_and(|w| w == "reckon") {
        // `coop-peer reckon FILE`: the recording's crowd sent by dead reckoning, offline.
        return reckon_report(words.get(1).ok_or("reckon FILE")?);
    }
    let mut role = Role::Guest;
    let (mut peer, mut bind, mut port) = (None::<String>, "127.0.0.1".to_owned(), DEFAULT_PORT);
    let (mut radius, mut speed, mut seconds, mut build) = (3.0f32, 1.4f32, 0u64, BUILD);
    let (mut clock, mut weather, mut fixed_model) = (None::<(u8, u8)>, 0u32, 0u64);
    // --vehicle HEX: the stand-in drives a vehicle of that model; --vehicle-period S: in it
    // for S seconds, on foot for S seconds, and so on (0: always in it).
    let (mut vehicle, mut vehicle_period, mut seat) = (0u64, 0f32, -1i8);
    let (mut record, mut replay) = (None::<String>, None::<String>);
    let mut debug_port = jaxe_coop::debug::DEFAULT_PORT;
    // --no-input: the vehicle updates carry no driver's controls (as an older sender's).
    let mut no_input = false;
    // --happenings: the stand-in falls into a ragdoll every 8 s and shoots ahead every 5 s.
    let mut happenings = false;
    // --scene: a mission's scene every 20 s: a cutscene from 8 s to 14 s, at whose end the
    // stand-in has moved 250 m (as a mission moves its player).
    let mut scene = false;
    // --put-off M: (replaying) the game's player is put M metres east of the recorded crowd, not among it.
    let mut put_off = 0.0f32;
    // --traffic N (host): N cars of the crowd drive circles round the game's player (20 m,
    // 28 m, ...), each stopping for 3 s every 15 s; once a second the copies' places are read
    // on the debug port and set against where the cars truly are.
    let mut traffic = 0usize;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let hex = |v: String| {
            u64::from_str_radix(v.trim_start_matches("0x"), 16)
                .map_err(|_| format!("{v:?} is not hex"))
        };
        match arg.as_str() {
            "host" => role = Role::Host,
            "guest" => role = Role::Guest,
            "--peer" => peer = Some(value()?),
            "--bind" => bind = value()?,
            "--port" => port = value()?.parse().map_err(|_| "--port: not a port")?,
            "--radius" => radius = value()?.parse().map_err(|_| "--radius: not a number")?,
            "--speed" => speed = value()?.parse().map_err(|_| "--speed: not a number")?,
            "--seconds" => seconds = value()?.parse().map_err(|_| "--seconds: not a number")?,
            "--build" => build = hex(value()?)?,
            "--model" => fixed_model = hex(value()?)?,
            "--vehicle" => vehicle = hex(value()?)?,
            "--seat" => seat = value()?.parse().map_err(|_| "--seat: -1 (driver) to 15")?,
            "--no-input" => no_input = true,
            "--happenings" => happenings = true,
            "--scene" => scene = true,
            "--traffic" => traffic = value()?.parse().map_err(|_| "--traffic: a count")?,
            "--put-off" => put_off = value()?.parse().map_err(|_| "--put-off: not a number")?,
            "--vehicle-period" => {
                vehicle_period = value()?
                    .parse()
                    .map_err(|_| "--vehicle-period: not a number")?
            }
            "--record" => record = Some(value()?),
            "--replay" => replay = Some(value()?),
            "--debug-port" => {
                debug_port = value()?.parse().map_err(|_| "--debug-port: not a port")?
            }
            "--weather" => weather = hex(value()?)? as u32,
            "--clock" => {
                let v = value()?;
                let (h, m) = v.split_once(':').ok_or("--clock: HH:MM")?;
                clock = Some((
                    h.parse().map_err(|_| "--clock: HH:MM")?,
                    m.parse().map_err(|_| "--clock: HH:MM")?,
                ));
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let ip: IpAddr = bind
        .parse()
        .map_err(|_| format!("--bind: {bind:?} is not an address"))?;
    let host = match role {
        Role::Host => None,
        Role::Guest => {
            let text = peer.unwrap_or_else(|| format!("127.0.0.1:{port}"));
            let text = if text.parse::<SocketAddr>().is_ok() {
                text
            } else {
                format!("{text}:{port}")
            };
            Some(
                text.parse::<SocketAddr>()
                    .map_err(|_| format!("--peer: {text:?} is not an address"))?,
            )
        }
    };
    let bind = SocketAddr::new(ip, if role == Role::Host { port } else { 0 });
    let net = Net::start(NetConfig {
        role,
        bind,
        host,
        hello: Hello::new(build, "coop-peer"),
        reckon: !matches!(
            std::env::var("JAXE_COOP_RECKON").as_deref(),
            Ok("off" | "0" | "false")
        ),
    })
    .map_err(|e| format!("{bind}: {e}"))?;
    println!(
        "coop-peer: {role:?} on {}{}",
        net.local_addr(),
        host.map_or(String::new(), |h| format!(", joining {h}"))
    );

    let mut recording = match &record {
        Some(path) => Some(std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?),
        None => None,
    };
    // (ms after the first, what) of the recording replayed.
    let mut replaying: Vec<(u64, Body)> = Vec::new();
    if let Some(path) = &replay {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let mut at = 0usize;
        while at + 10 <= bytes.len() {
            let ms = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or_default());
            let len = usize::from(u16::from_le_bytes([bytes[at + 8], bytes[at + 9]]));
            let Some(data) = bytes.get(at + 10..at + 10 + len) else {
                break;
            };
            if let Ok(Packet { body, .. }) = Packet::decode(data)
                && matches!(
                    body,
                    Body::Crowd(_) | Body::Look(_) | Body::CrowdOutfit(_) | Body::World(_)
                )
            {
                replaying.push((ms, body));
            }
            at += 10 + len;
        }
        let first = replaying.first().map_or(0, |r| r.0);
        for r in &mut replaying {
            r.0 -= first;
        }
        let count = |f: fn(&Body) -> bool| replaying.iter().filter(|r| f(&r.1)).count();
        println!(
            "coop-peer: to replay over {} ms: {} crowd parts, {} looks, {} crowd outfits, {} clock readings",
            replaying.last().map_or(0, |r| r.0),
            count(|b| matches!(b, Body::Crowd(_))),
            count(|b| matches!(b, Body::Look(_))),
            count(|b| matches!(b, Body::CrowdOutfit(_))),
            count(|b| matches!(b, Body::World(_))),
        );
    }
    // Where the recorded crowd is: the middle of its first look.
    let crowd_at = replaying.iter().find_map(|(_, b)| match b {
        Body::Crowd(part) if part.count > 0 => {
            let n = f32::from(part.count);
            let sum = part.entries[..usize::from(part.count)]
                .iter()
                .fold([0f32; 3], |a, e| {
                    [a[0] + e.pos[0], a[1] + e.pos[1], a[2] + e.pos[2]]
                });
            Some(sum.map(|v| v / n))
        }
        _ => None,
    });
    let mut put_there: Option<Instant> = None;
    let mut reported = Instant::now();
    let mut world_now: Option<(u64, WorldState)> = None;
    let mut crowd_now = std::collections::HashSet::<u16>::new();
    let mut crowd_heard = std::collections::HashSet::<u16>::new();
    // Host: ids of the guest's own crowd heard (crowd ownership on in the game).
    let mut guest_crowd = std::collections::HashSet::<u16>::new();
    let (mut next_part, mut replay_from, mut recorded) = (0usize, None::<u64>, 0u64);
    let started = Instant::now();
    let mut printed = Instant::now();
    let mut was_connected = false;
    let mut centre: Option<[f32; 3]> = None;
    let mut model = 0u64;
    let (mut ragdoll_at, mut shot_at) = (0u64, 0u64);
    let mut jumped_in = u32::MAX;
    let mut cars = Traffic::new(traffic);
    loop {
        std::thread::sleep(Duration::from_millis(16));
        let now = net.now_ms();
        let t = started.elapsed().as_secs_f32();
        let mut shared = net.shared();
        let theirs = shared.remote.sample(now);
        // The stand-in wears what the game's player wears.
        shared.outfit_out = shared.outfit_in;
        if let (true, true, Some(me)) = (happenings, shared.connected, shared.local) {
            use jaxe_coop::events::{Event, What};
            if now >= ragdoll_at + 8000 {
                ragdoll_at = now;
                let what = What::Ragdoll {
                    start: true,
                    min_ms: 1500,
                    max_ms: 1500,
                    push: [0.0; 3],
                };
                shared.happenings_out.push(Event {
                    id: 0,
                    t_ms: me.t_ms,
                    subject: 0,
                    what,
                });
            }
            if now >= shot_at + 5000 {
                shot_at = now;
                let target = [
                    me.pos[0] - me.heading.sin() * 30.0,
                    me.pos[1] + me.heading.cos() * 30.0,
                    me.pos[2] + 0.5,
                ];
                shared.happenings_out.push(Event {
                    id: 0,
                    t_ms: me.t_ms,
                    subject: 0,
                    what: What::Shot {
                        weapon: 0x5875_B5DC,
                        target,
                    },
                });
            }
        }
        if let Some(sample) = &theirs {
            // Follows the game's player slowly, so the circle stays in sight.
            // (With --scene it stays put: the game's player is to come to it.)
            let fresh = centre.is_none();
            let c = centre.get_or_insert(sample.pos);
            for i in 0..3 {
                if !scene || fresh {
                    c[i] += (sample.pos[i] - c[i]) * 0.02;
                }
            }
            if sample.latest.model != 0 {
                model = sample.latest.model;
            }
            if fixed_model != 0 {
                model = fixed_model;
            }
        }
        let cycle = (t / 20.0) as u32;
        let in_scene = scene && (8.0..14.0).contains(&(t % 20.0));
        if scene
            && t % 20.0 >= 14.0
            && jumped_in != cycle
            && let Some(c) = centre.as_mut()
        {
            jumped_in = cycle;
            c[0] += 250.0;
            println!("scene over: moved 250 m");
        }
        shared.local = centre.filter(|_| shared.connected).map(|c| {
            let w = speed / radius.max(0.1);
            let (sin, cos) = (w * t).sin_cos();
            let vel = [-sin * speed, cos * speed, 0.0];
            PlayerState {
                t_ms: now as u32,
                pos: [c[0] + cos * radius, c[1] + sin * radius, c[2]],
                vel,
                // The game's headings: 0 faces +y, counter-clockwise, in radians.
                heading: (-vel[0]).atan2(vel[1]),
                model,
                move_state: if speed > 5.5 {
                    MOVE_SPRINT
                } else if speed > 2.5 {
                    MOVE_RUN
                } else {
                    MOVE_WALK
                },
                flags: if in_scene {
                    jaxe_coop::proto::FLAG_CUTSCENE
                } else {
                    0
                },
                health: 200,
            }
        });
        if role == Role::Host
            && shared.connected
            && let Some(c) = centre
        {
            cars.step(now, c, &mut shared.crowd_out);
        }
        drop(shared);
        if traffic > 0 && cars.check_due(now) {
            cars.check(debug_port);
        }
        let mut shared = net.shared();
        let driving =
            vehicle != 0 && (vehicle_period <= 0.0 || (t / vehicle_period) as u32 % 2 == 0);
        shared.vehicle_out = shared.local.filter(|_| driving).map(|state| VehicleState {
            state: PlayerState {
                model: vehicle,
                move_state: MOVE_VEHICLE,
                ..state
            },
            pitch: 0.0,
            roll: 0.0,
            seat,
            // A car on this circle turns its wheels about atan(wheelbase / radius), to the left.
            steer: (2.6 / radius.max(0.1)).atan() * speed.signum(),
            // Controls for that circle: a steady throttle (the copy's own bending makes up the
            // rest) and the wheel turned left as far as the circle needs, of about 0.6 rad at full.
            input: (!no_input).then_some(CarInput {
                throttle: 0.35 * speed.signum(),
                brake: 0.0,
                steer: ((2.6 / radius.max(0.1)).atan() / 0.6).min(1.0),
                handbrake: 0.0,
            }),
        });
        if let (true, Some(local)) = (driving, shared.local.as_mut()) {
            local.move_state = MOVE_VEHICLE;
        }
        if role == Role::Host && clock.is_none() && !replaying.is_empty() {
            shared.world_out = world_now.map(|(_, w)| w);
        } else if role == Role::Host {
            shared.world_out = clock.map(|(hour, minute)| WorldState {
                hour,
                minute,
                second: (t as u32 % 60) as u8,
                weather_prev: weather,
                weather_next: weather,
                blend: 0.0,
            });
        }
        let mut heard: Vec<(u64, Body)> = std::mem::take(&mut shared.crowd_in)
            .into_iter()
            .map(|(at, part)| (at, Body::Crowd(part)))
            .collect();
        heard.extend(
            std::mem::take(&mut shared.looks_in)
                .into_iter()
                .map(|l| (now, Body::Look(l))),
        );
        heard.extend(
            std::mem::take(&mut shared.crowd_outfits_in)
                .into_iter()
                .map(|o| (now, Body::CrowdOutfit(o))),
        );
        if let Some((at, w)) = shared.world_in
            && world_now.is_none_or(|(was, _)| was != at)
        {
            world_now = Some((at, w));
            heard.push((at, Body::World(w)));
        }
        for (at, body) in heard {
            if let Body::Crowd(part) = &body {
                crowd_heard.extend(part.entries[..usize::from(part.count)].iter().map(|e| e.id));
                for e in &part.entries[..usize::from(part.count)] {
                    if e.id & jaxe_coop::owner::GUEST_ID_BIT != 0
                        && guest_crowd.insert(e.id)
                        && guest_crowd.len() % 10 == 1
                    {
                        println!("heard the guest's own crowd: {} ids", guest_crowd.len());
                    }
                }
            }
            if let Some(file) = recording.as_mut() {
                let data = Packet {
                    session: 0,
                    seq: 0,
                    body,
                }
                .encode();
                let mut record = at.to_le_bytes().to_vec();
                record.extend((data.len() as u16).to_le_bytes());
                record.extend(data);
                file.write_all(&record)
                    .map_err(|e| format!("recording: {e}"))?;
                recorded += 1;
            }
        }
        if shared.connected && !replaying.is_empty() {
            let from = *replay_from.get_or_insert(now);
            while let Some(&(ms, body)) = replaying.get(next_part) {
                if now.saturating_sub(from) < ms {
                    break;
                }
                match body {
                    Body::Crowd(part) => {
                        if part.snapshot != 0 {
                            crowd_now.extend(
                                part.entries[..usize::from(part.count)].iter().map(|e| e.id),
                            );
                        }
                        shared.crowd_out.push(jaxe_coop::proto::Crowd {
                            t_ms: now as u32,
                            ..part
                        });
                    }
                    Body::Look(look) => shared.looks_out.push(look),
                    Body::CrowdOutfit(outfit) => shared.crowd_outfits_out.push(outfit),
                    // The recorded clock and weather, unless given.
                    Body::World(w) if clock.is_none() => world_now = Some((now, w)),
                    _ => {}
                }
                next_part += 1;
            }
            if next_part >= replaying.len() {
                (next_part, replay_from) = (0, None);
            }
        }
        // What it measures of itself, once a second, as a game does.
        if shared.connected && reported.elapsed() >= Duration::from_secs(1) {
            reported = Instant::now();
            let mut r = Report {
                t_ms: now as u32,
                values: [0; F::Count as usize],
            };
            r.set(F::InWorld, 1);
            let world = shared.world_out.or(shared.world_in.map(|(_, w)| w));
            if let Some(w) = world {
                r.set(
                    F::ClockS,
                    i64::from(w.hour) * 3600 + i64::from(w.minute) * 60 + i64::from(w.second),
                );
                r.set(F::WeatherPrev, i64::from(w.weather_prev as i32));
                r.set(F::WeatherNext, i64::from(w.weather_next as i32));
                r.set(F::BlendPermille, (w.blend * 1000.0) as i64);
            }
            if let (Some(me), Some(them)) = (shared.local, &theirs) {
                r.set(
                    F::ApartM,
                    jaxe_coop::puppet::distance(me.pos, them.pos) as i64,
                );
            }
            // It draws no copy: the game's player counts as shown where it is.
            r.set(F::GhostLive, i64::from(theirs.is_some()));
            r.set(F::RttMs, shared.rtt_ms.map_or(-1, i64::from));
            let crowd = if role == Role::Host {
                std::mem::take(&mut crowd_now)
            } else {
                std::mem::take(&mut crowd_heard)
            };
            r.set(
                F::Sharing,
                i64::from(role == Role::Guest || !replaying.is_empty()),
            );
            r.set(F::CrowdHeard, crowd.len() as i64);
            shared.report_out = Some(r);
        }
        // Put among the recorded crowd once the game's player is in the world, and again if it was moved away.
        let in_world = theirs.as_ref().is_some_and(|s| s.latest.model != 0);
        if let (true, Some(mut at)) = (in_world && shared.connected, crowd_at) {
            at[0] += put_off;
            let far = theirs
                .as_ref()
                .is_some_and(|s| jaxe_coop::puppet::distance(s.pos, at) > 30.0);
            if far && put_there.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
                put_there = Some(Instant::now());
                let line = format!("tp {} {} {}", at[0], at[1], at[2] + 1.0);
                match jaxe_coop::debug::ask(debug_port, &line) {
                    Ok(answer) => println!("coop-peer: {line}: {answer}"),
                    Err(e) => println!("coop-peer: {line}: debug port {debug_port}: {e}"),
                }
            }
        }
        let (connected, name, rtt, stats) = (
            shared.connected,
            shared.peer_name.clone(),
            shared.rtt_ms,
            shared.stats,
        );
        drop(shared);
        if connected != was_connected {
            was_connected = connected;
            println!(
                "coop-peer: {}",
                if connected {
                    format!("connected to {name:?}")
                } else {
                    "disconnected".to_owned()
                }
            );
        }
        if printed.elapsed() >= Duration::from_secs(2) {
            printed = Instant::now();
            println!(
                "coop-peer: {} rtt {:?} sent {} received {} lost {} recorded {recorded} replayed {next_part} | them {}",
                if connected { "connected" } else { "waiting" },
                rtt,
                stats.sent,
                stats.received,
                stats.lost,
                theirs.map_or("nothing yet".to_owned(), |s| format!(
                    "({:.1}, {:.1}, {:.1}) heading {:.2} model {:#x} move {} {:?} {} ms old",
                    s.pos[0],
                    s.pos[1],
                    s.pos[2],
                    s.heading,
                    s.latest.model,
                    s.latest.move_state,
                    s.mode,
                    s.age_ms
                )),
            );
        }
        if seconds != 0 && started.elapsed().as_secs() >= seconds {
            return Ok(());
        }
    }
}

/// Runs a recording's crowd (each entry as the host read it every 100 ms: the truth) through
/// the host's dead reckoning: which entries it would send, and how far the guest's guess
/// (run on from what it was sent, as the guest runs it) is from the truth at each reading.
fn reckon_report(path: &str) -> Result<(), String> {
    use jaxe_coop::crowd::reckon_policy;
    use jaxe_coop::proto::CROWD_VEHICLE;
    use jaxe_coop::reckon::{Kin, Track, decide, error, predict};
    use std::collections::HashMap;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut parts = Vec::new();
    let mut at = 0usize;
    while at + 10 <= bytes.len() {
        let len = usize::from(u16::from_le_bytes([bytes[at + 8], bytes[at + 9]]));
        let Some(data) = bytes.get(at + 10..at + 10 + len) else {
            break;
        };
        if let Ok(Packet {
            body: Body::Crowd(c),
            ..
        }) = Packet::decode(data)
        {
            parts.push(c);
        }
        at += 10 + len;
    }
    // Per kind (0 peds, 1 vehicles): readings, sent, errors (m) at readings not sent.
    let mut readings = [0u64; 2];
    let mut sent = [0u64; 2];
    let mut errs: [Vec<f32>; 2] = [Vec::new(), Vec::new()];
    let mut tracks: HashMap<u16, Track> = HashMap::new();
    let (mut first_t, mut last_t) = (None::<u32>, 0u32);
    let mut beats = std::collections::BTreeMap::<u32, u64>::new();
    for c in &parts {
        first_t.get_or_insert(c.t_ms);
        last_t = c.t_ms;
        for e in c.entries() {
            let k = usize::from(e.kind == CROWD_VEHICLE);
            let mode = if k == 1 {
                u8::from(e.driver != 0)
            } else {
                e.move_state
            };
            let kin = Kin {
                t_ms: c.t_ms,
                pos: e.pos,
                vel: e.vel,
                heading: e.heading,
                mode,
            };
            let policy = reckon_policy(e.kind);
            let track = tracks.entry(e.id).or_default();
            readings[k] += 1;
            if let Some(last) = track.last {
                let guess = predict(&policy, track.prev.as_ref(), &last, c.t_ms);
                errs[k].push(error(&guess, &kin).pos_m);
            }
            if decide(&policy, track, &kin).is_some() {
                track.accept(kin);
                sent[k] += 1;
                *beats.entry(c.t_ms).or_default() += 1;
            }
        }
    }
    let seconds = f64::from(last_t.wrapping_sub(first_t.unwrap_or(last_t))) / 1000.0;
    let wire = |entries: u64, parts: u64| (entries * 48 + parts * (28 + 12 + 8)) as f64;
    let all: u64 = readings.iter().sum();
    let kept: u64 = sent.iter().sum();
    println!(
        "{} parts over {seconds:.0} s, {} readings",
        parts.len(),
        all
    );
    for (k, name) in ["peds", "vehicles"].iter().enumerate() {
        let mut e = errs[k].clone();
        e.sort_by(f32::total_cmp);
        let q = |f: f64| {
            e.get(((e.len() as f64 - 1.0) * f).round() as usize)
                .copied()
                .unwrap_or(0.0)
        };
        let mean = e.iter().sum::<f32>() / e.len().max(1) as f32;
        println!(
            "{name}: sent {} of {} ({:.0} %); guest's guess off by mean {mean:.2} m, 95 % under {:.2} m, worst {:.2} m",
            sent[k],
            readings[k],
            100.0 * sent[k] as f64 / readings[k].max(1) as f64,
            q(0.95),
            q(1.0)
        );
    }
    let parts_all = parts.len() as u64;
    let parts_kept = beats.values().map(|n| n.div_ceil(24)).sum::<u64>();
    println!(
        "crowd bytes per second: every entry {:.1} kB/s, by dead reckoning {:.1} kB/s",
        wire(all, parts_all) / seconds.max(1.0) / 1000.0,
        wire(kept, parts_kept) / seconds.max(1.0) / 1000.0
    );
    Ok(())
}

/// `--traffic`: cars of the crowd on circles round a centre, sent as a host's game sends
/// its crowd (dead reckoning on), and measured against the game's copies of them.
struct Traffic {
    /// Per car: distance along its circle (m), speed (m/s).
    cars: Vec<(f32, f32)>,
    tracks: std::collections::HashMap<u16, jaxe_coop::reckon::Track>,
    snapshot: u16,
    last_ms: u64,
    centre: [f32; 3],
    checked_ms: u64,
    /// Copy errors (m) seen so far, and how many were missing.
    errors: Vec<f32>,
    heading_errors: Vec<f32>,
    missing: u32,
    checks: u32,
}

const TRAFFIC_MODEL: u64 = 0xF061_C096_18DF_81F2;
const TRAFFIC_DRIVER: u64 = 0xfbf1_dae4_1545_b75d;
const CRUISE: f32 = 12.0;

impl Traffic {
    fn new(n: usize) -> Self {
        Self {
            cars: (0..n).map(|i| (i as f32 * 17.0, CRUISE)).collect(),
            tracks: Default::default(),
            snapshot: 0,
            last_ms: 0,
            centre: [0.0; 3],
            checked_ms: 0,
            errors: Vec::new(),
            heading_errors: Vec::new(),
            missing: 0,
            checks: 0,
        }
    }

    fn radius(i: usize) -> f32 {
        20.0 + 8.0 * i as f32
    }

    /// Where car `i` is: place, velocity, heading.
    fn kin(&self, i: usize) -> ([f32; 3], [f32; 3], f32) {
        let r = Self::radius(i);
        let (s, v) = self.cars[i];
        // Every other car goes the other way round.
        let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
        let a = dir * s / r;
        let (sin, cos) = a.sin_cos();
        let pos = [
            self.centre[0] + cos * r,
            self.centre[1] + sin * r,
            self.centre[2],
        ];
        let vel = [-sin * v * dir, cos * v * dir, 0.0];
        // Standing, it faces the way it went.
        let (hx, hy) = (-sin * dir, cos * dir);
        (pos, vel, (-hx).atan2(hy))
    }

    fn step(&mut self, now: u64, centre: [f32; 3], out: &mut Vec<jaxe_coop::proto::Crowd>) {
        if self.cars.is_empty() {
            return;
        }
        if self.last_ms == 0 {
            self.centre = centre;
            self.last_ms = now;
            return;
        }
        // Read 10 times a second, as the game reads its crowd.
        if now < self.last_ms + 100 {
            return;
        }
        let dt = (now - self.last_ms) as f32 / 1000.0;
        self.last_ms = now;
        let t = now as f32 / 1000.0;
        for (i, car) in self.cars.iter_mut().enumerate() {
            // A 15 s cycle per car: cruise, brake at 6 m/s², stand 3 s, pull away at 3 m/s².
            let phase = (t + i as f32 * 4.0) % 15.0;
            let target = if (9.0..12.0).contains(&phase) {
                0.0
            } else {
                CRUISE
            };
            let rate = if target < car.1 { 6.0 } else { 3.0 };
            car.1 = if target < car.1 {
                (car.1 - rate * dt).max(target)
            } else {
                (car.1 + rate * dt).min(target)
            };
            car.0 += car.1 * dt;
        }
        use jaxe_coop::proto::{CROWD_VEHICLE, CrowdEntry};
        use jaxe_coop::reckon::{Kin, decide};
        let mut entries = Vec::new();
        for i in 0..self.cars.len() {
            let (pos, vel, heading) = self.kin(i);
            let id = i as u16 + 1;
            let kin = Kin {
                t_ms: now as u32,
                pos,
                vel,
                heading,
                mode: 1,
            };
            let dist = ((pos[0] - centre[0]).powi(2) + (pos[1] - centre[1]).powi(2)).sqrt();
            let policy = jaxe_coop::crowd::reckon_policy(CROWD_VEHICLE).at_distance(dist);
            let track = self.tracks.entry(id).or_default();
            if decide(&policy, track, &kin).is_some() {
                track.accept(kin);
                entries.push(CrowdEntry {
                    id,
                    kind: CROWD_VEHICLE,
                    model: TRAFFIC_MODEL,
                    pos,
                    vel,
                    heading,
                    driver: TRAFFIC_DRIVER,
                    ..CrowdEntry::default()
                });
            }
        }
        // As the game sends it: only the cars due (the guest runs the rest on).
        self.snapshot = self.snapshot.wrapping_add(1);
        let mut all = entries;
        all.sort_by_key(|e| e.id);
        out.extend(jaxe_coop::crowd::parts(&all, now as u32, self.snapshot));
    }

    fn check_due(&self, now: u64) -> bool {
        self.last_ms != 0 && now >= self.checked_ms + 1000
    }

    fn check(&mut self, port: u16) {
        self.checked_ms = self.last_ms;
        let Ok(answer) = jaxe_coop::debug::ask(port, "copies") else {
            return;
        };
        let mut seen = std::collections::HashMap::new();
        for item in answer.split(';') {
            let v: Vec<f32> = item
                .split_whitespace()
                .filter_map(|w| w.parse().ok())
                .collect();
            if v.len() == 5 {
                seen.insert(v[0] as u16, ([v[1], v[2], v[3]], v[4]));
            }
        }
        self.checks += 1;
        let mut line = Vec::new();
        for i in 0..self.cars.len() {
            let (pos, _, heading) = self.kin(i);
            match seen.get(&(i as u16 + 1)) {
                Some((at, h)) => {
                    let e = ((at[0] - pos[0]).powi(2) + (at[1] - pos[1]).powi(2)).sqrt();
                    let dh = ((h - heading + std::f32::consts::PI)
                        .rem_euclid(std::f32::consts::TAU)
                        - std::f32::consts::PI)
                        .abs();
                    self.errors.push(e);
                    self.heading_errors.push(dh);
                    line.push(format!("{e:.1}"));
                }
                None => {
                    self.missing += 1;
                    line.push("-".into());
                }
            }
        }
        if self.checks % 5 == 0 {
            let q = |v: &Vec<f32>, p: f32| {
                let mut v = v.clone();
                v.sort_by(f32::total_cmp);
                v.get(((v.len() as f32 * p) as usize).min(v.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or(0.0)
            };
            println!(
                "traffic: copies off from the true cars (m) now [{}]; so far median {:.2} p95 {:.2} worst {:.2}, heading median {:.3} p95 {:.3} rad, missing {}",
                line.join(" "),
                q(&self.errors, 0.5),
                q(&self.errors, 0.95),
                q(&self.errors, 1.0),
                q(&self.heading_errors, 0.5),
                q(&self.heading_errors, 0.95),
                self.missing
            );
        }
    }
}
