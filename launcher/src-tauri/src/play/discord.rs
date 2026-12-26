//! Discord's own pipe on this PC: `release/launcher/discord.ps1`. Everything happens on a thread of its own, so a
//! Discord that hangs holds nothing up. One that is closed, or opened later, is found again by itself.

use std::io;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// `$DiscordAppId`, the same for every player.
const APPLICATION: &str = "1583664084044353639";
/// How long after a failed try the next one comes.
const AGAIN: Duration = if cfg!(test) {
    Duration::from_millis(40)
} else {
    Duration::from_secs(5)
};
/// How often an open connection is looked at: Discord asks whether this side still lives.
const LOOK: Duration = Duration::from_millis(250);
/// A longer message is none of Discord's.
const LONGEST: u32 = 1 << 20;

/// What a frame of the pipe is.
mod op {
    pub const HANDSHAKE: u32 = 0;
    pub const FRAME: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const PING: u32 = 3;
    pub const PONG: u32 = 4;
}

#[derive(Default)]
struct Wanted {
    activity: Option<Value>,
    /// Counts the changes, so that each is sent once.
    change: u64,
}

#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

/// The activity to show, `None` for nothing.
#[derive(Default)]
pub struct Discord {
    shared: Arc<Shared>,
    started: OnceLock<()>,
}

impl Discord {
    /// What Discord is to show now.
    #[cfg(test)]
    pub fn wanted(&self) -> Option<Value> {
        self.shared.lock().activity.clone()
    }

    pub fn show(&self, activity: Option<Value>) {
        let mut wanted = self.shared.lock();
        if wanted.activity == activity {
            return;
        }
        // Without Windows there is no pipe to find, and a test tells nobody anything.
        if activity.is_some() && cfg!(all(windows, not(test))) {
            self.started.get_or_init(|| {
                let shared = self.shared.clone();
                thread::spawn(move || shared.work(pipe::open));
            });
        }
        wanted.activity = activity;
        wanted.change += 1;
        self.shared.changed.notify_all();
    }
}

/// The pipe, or what stands in for it. Neither way waits: a Discord that stops in the middle of a message must not keep
/// the connection open once the setting is off.
trait Pipe {
    /// Adds what has arrived, which can be a part of a message. An error once the other side is gone.
    fn read(&mut self, into: &mut Vec<u8>) -> io::Result<()>;
    /// Sends as much as there is room for, and says how much that was.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until something else is wanted, at most this long. What is wanted then, and whether it is another one.
    fn wait(&self, change: u64, limit: Duration) -> (Option<Value>, u64) {
        let same = |wanted: &mut Wanted| wanted.change == change;
        let wait = self.changed.wait_timeout_while(self.lock(), limit, same);
        let (wanted, _) = wait.unwrap_or_else(PoisonError::into_inner);
        (wanted.activity.clone(), wanted.change)
    }

    /// `WorkerLoop`. Ends with the program.
    fn work<P: Pipe>(&self, mut open: impl FnMut() -> Option<P>) {
        let mut change = 0;
        loop {
            let wanted;
            (wanted, change) = self.wait(change, Duration::from_secs(3600));
            if wanted.is_none() {
                continue;
            }
            let tried = Instant::now();
            if let Some(pipe) = open() {
                let _ = self.talk(pipe);
            }
            // The setting went off meanwhile: the next `wait` sees it at once.
            while self.lock().activity.is_some() && tried.elapsed() < AGAIN {
                let left = AGAIN.saturating_sub(tried.elapsed());
                let now = self.lock().change;
                self.wait(now, left);
            }
            change = 0;
        }
    }

    /// One connection, from the handshake until Discord closes it, it fails, or nothing is to be shown any more.
    /// Dropping the pipe takes the activity away.
    fn talk<P: Pipe>(&self, mut pipe: P) -> io::Result<()> {
        let hello = json!({ "v": 1, "client_id": APPLICATION });
        let mut leaving = frame(op::HANDSHAKE, hello.to_string().as_bytes());
        let mut arrived = vec![];
        let (mut ready, mut sent, mut seen) = (false, 0, 0);
        loop {
            // Not before the answers to the last messages are out, or they could pile up.
            if leaving.is_empty() {
                pipe.read(&mut arrived)?;
                while let Some((op, data)) = take(&mut arrived)? {
                    match op {
                        op::FRAME => ready |= is_ready(&data),
                        op::PING => leaving.extend(frame(op::PONG, &data)),
                        op::CLOSE => return Ok(()),
                        _ => {}
                    }
                }
            }
            if !leaving.is_empty() {
                let gone = pipe.write(&leaving)?;
                leaving.drain(..gone);
            }
            let calm = sent != 0 && leaving.is_empty();
            let activity;
            (activity, seen) = self.wait(seen, if calm { LOOK } else { LOOK / 5 });
            let Some(activity) = activity else {
                return Ok(());
            };
            if ready && sent != seen && leaving.is_empty() {
                let message = set_activity(&activity, seen).to_string();
                leaving = frame(op::FRAME, message.as_bytes());
                sent = seen;
            }
        }
    }
}

fn is_ready(data: &[u8]) -> bool {
    serde_json::from_slice::<Value>(data).is_ok_and(|message| message["evt"] == "READY")
}

/// The nonce names the request in Discord's answer. It only has to be another one each time.
fn set_activity(activity: &Value, change: u64) -> Value {
    let process = std::process::id();
    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": process, "activity": activity },
        "nonce": format!("{process}-{change}"),
    })
}

/// A frame: what it is and its length, both little-endian, then the data.
fn frame(op: u32, data: &[u8]) -> Vec<u8> {
    let length = u32::try_from(data.len()).expect("no message is that long");
    let head = [op.to_le_bytes(), length.to_le_bytes()];
    [head.as_flattened(), data].concat()
}

/// Takes the first frame out of what has arrived, once all of it is there.
fn take(arrived: &mut Vec<u8>) -> io::Result<Option<(u32, Vec<u8>)>> {
    let Some((&[a, b, c, d, length @ ..], rest)) = arrived.split_first_chunk::<8>() else {
        return Ok(None);
    };
    let (op, length) = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes(length));
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let Some(data) = rest.get(..length as usize).map(<[u8]>::to_vec) else {
        return Ok(None);
    };
    arrived.drain(..8 + data.len());
    Ok(Some((op, data)))
}

#[cfg(windows)]
mod pipe {
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
    use windows_sys::Win32::System::Pipes::{PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState};

    /// Whichever of Discord's pipes is there: each of its editions that runs has one.
    pub fn open() -> Option<File> {
        let pipe = (0..10).find_map(|i| {
            OpenOptions::new()
                .read(true)
                .write(true)
                // Whoever made the pipe may see who asks, but not act as them.
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(format!(r"\\.\pipe\discord-ipc-{i}"))
                .ok()
        })?;
        // SAFETY: the handle is open as long as the file, and what is not to be set may be null. A pipe that refuses
        // still works; only writing to a full one then waits.
        unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_NOWAIT, null(), null()) };
        Some(pipe)
    }

    impl super::Pipe for File {
        fn read(&mut self, into: &mut Vec<u8>) -> io::Result<()> {
            let mut ready = 0;
            // SAFETY: the handle is open as long as the file, and only the number of bytes is asked for.
            let ok = unsafe {
                PeekNamedPipe(
                    self.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut ready,
                    null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if ready > 0 {
                let mut bytes = vec![0; ready.min(super::LONGEST) as usize];
                let length = Read::read(self, &mut bytes)?;
                into.extend(&bytes[..length]);
            }
            Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Write::write(self, bytes)
        }
    }
}

#[cfg(not(windows))]
mod pipe {
    use std::io;

    /// There is no Discord to find here.
    pub struct Nobody;

    impl super::Pipe for Nobody {
        fn read(&mut self, _: &mut Vec<u8>) -> io::Result<()> {
            Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
    }

    pub fn open() -> Option<Nobody> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};

    use super::*;

    const LONG: Duration = Duration::from_secs(5);
    const SHORT: Duration = Duration::from_millis(500);

    /// What the two ends share: the bytes on their way to the launcher, and how many of its own Discord still takes.
    #[derive(Clone)]
    struct Wire {
        sent: Arc<Mutex<Vec<u8>>>,
        room: Arc<AtomicUsize>,
    }

    /// One connection as Discord sees it.
    struct Theirs {
        wire: Wire,
        frames: Receiver<(u32, Value)>,
    }

    /// The launcher's end of it.
    struct Ours {
        wire: Wire,
        /// What was written of a frame that is not complete.
        part: Vec<u8>,
        frames: Sender<(u32, Value)>,
    }

    impl Pipe for Ours {
        fn read(&mut self, into: &mut Vec<u8>) -> io::Result<()> {
            into.append(&mut self.wire.sent.lock().unwrap());
            Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let room = &self.wire.room;
            let fits = bytes.len().min(room.load(Ordering::Relaxed));
            room.fetch_sub(fits, Ordering::Relaxed);
            self.part.extend(&bytes[..fits]);
            while let Some((op, data)) = take(&mut self.part)? {
                let data = serde_json::from_slice(&data).unwrap();
                self.frames.send((op, data)).map_err(io::Error::other)?;
            }
            Ok(fits)
        }
    }

    impl Theirs {
        fn raw(&self, bytes: &[u8]) {
            self.wire.sent.lock().unwrap().extend(bytes);
        }

        fn send(&self, op: u32, message: &Value) {
            self.raw(&frame(op, message.to_string().as_bytes()));
        }

        fn takes(&self, bytes: usize) {
            self.wire.room.store(bytes, Ordering::Relaxed);
        }

        fn next(&self) -> (u32, Value) {
            self.frames.recv_timeout(LONG).unwrap()
        }

        fn shown(&self) -> Value {
            let (op, message) = self.next();
            assert_eq!((op, &message["cmd"]), (op::FRAME, &json!("SET_ACTIVITY")));
            assert_eq!(message["args"]["pid"], std::process::id());
            message["args"]["activity"].clone()
        }

        fn greeted(&self) {
            let hello = json!({ "v": 1, "client_id": APPLICATION });
            assert_eq!(self.next(), (op::HANDSHAKE, hello));
        }

        fn closed(&self) {
            assert_eq!(
                self.frames.recv_timeout(LONG),
                Err(RecvTimeoutError::Disconnected)
            );
        }
    }

    /// Discord opened `closed` tries later. Each connection the launcher then makes arrives in the channel.
    fn discord(mut closed: u32) -> (Arc<Shared>, Receiver<Theirs>) {
        let shared = Arc::new(Shared::default());
        let (made, connections) = channel();
        let worker = shared.clone();
        thread::spawn(move || {
            worker.work(|| {
                if closed > 0 {
                    closed -= 1;
                    return None;
                }
                let wire = Wire {
                    sent: Arc::default(),
                    room: Arc::new(AtomicUsize::new(1 << 30)),
                };
                let (ours, theirs) = channel();
                let theirs = Theirs {
                    wire: wire.clone(),
                    frames: theirs,
                };
                made.send(theirs).ok()?;
                Some(Ours {
                    wire,
                    part: vec![],
                    frames: ours,
                })
            });
        });
        (shared, connections)
    }

    fn show(shared: &Shared, activity: Option<Value>) {
        let mut wanted = shared.lock();
        wanted.activity = activity;
        wanted.change += 1;
        shared.changed.notify_all();
    }

    fn ready() -> Value {
        json!({ "cmd": "DISPATCH", "evt": "READY", "data": {} })
    }

    #[test]
    fn an_activity_is_sent_once_discord_is_ready_and_again_when_it_changes() {
        let (shared, connections) = discord(0);
        assert!(connections.recv_timeout(SHORT / 5).is_err());
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        pipe.send(op::FRAME, &json!({ "evt": "OTHER" }));
        assert!(pipe.frames.recv_timeout(SHORT / 2).is_err());
        // Two changes meanwhile: only the last one counts.
        show(&shared, Some(json!(2)));
        show(&shared, Some(json!(3)));
        pipe.send(op::FRAME, &ready());
        assert_eq!(pipe.shown(), 3);
        assert!(pipe.frames.recv_timeout(SHORT).is_err());
        show(&shared, Some(json!(4)));
        assert_eq!(pipe.shown(), 4);
        // Discord asks whether this side still lives.
        pipe.send(op::PING, &json!("are you there"));
        assert_eq!(pipe.next(), (op::PONG, json!("are you there")));
    }

    #[test]
    fn switching_it_off_ends_the_connection_and_on_makes_a_new_one() {
        let (shared, connections) = discord(0);
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        show(&shared, None);
        pipe.closed();
        assert!(connections.recv_timeout(SHORT / 2).is_err());
        show(&shared, Some(json!(1)));
        connections.recv_timeout(LONG).unwrap().greeted();
    }

    #[test]
    fn a_message_in_pieces_is_read_once_it_is_complete() {
        let (shared, connections) = discord(0);
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        let message = frame(op::FRAME, ready().to_string().as_bytes());
        for part in [&message[..3], &message[3..20]] {
            pipe.raw(part);
            assert!(pipe.frames.recv_timeout(SHORT / 2).is_err());
        }
        // The end of it comes with the next message.
        pipe.raw(&[&message[20..], &frame(op::PING, b"7")].concat());
        assert_eq!(pipe.next(), (op::PONG, json!(7)));
        assert_eq!(pipe.shown(), 1);
    }

    #[test]
    fn a_discord_that_stops_in_the_middle_of_a_message_does_not_keep_the_connection() {
        let (shared, connections) = discord(0);
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        pipe.raw(&frame(op::FRAME, b"{}")[..9]);
        assert!(pipe.frames.recv_timeout(SHORT / 2).is_err());
        show(&shared, None);
        pipe.closed();
    }

    #[test]
    fn a_discord_that_takes_no_more_gets_the_rest_later_and_does_not_keep_the_connection() {
        let (shared, connections) = discord(0);
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        pipe.takes(10);
        pipe.send(op::FRAME, &ready());
        assert!(pipe.frames.recv_timeout(SHORT / 2).is_err());
        // The one on its way arrives whole, then the last of the changes since.
        show(&shared, Some(json!(2)));
        show(&shared, Some(json!(3)));
        pipe.takes(1 << 30);
        assert_eq!((pipe.shown(), pipe.shown()), (1.into(), 3.into()));
        pipe.takes(0);
        show(&shared, Some(json!(4)));
        assert!(pipe.frames.recv_timeout(SHORT / 2).is_err());
        show(&shared, None);
        pipe.closed();
    }

    #[test]
    fn a_discord_that_opens_later_or_goes_away_is_found_again() {
        let (shared, connections) = discord(3);
        show(&shared, Some(json!(1)));
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        pipe.send(op::CLOSE, &json!({ "code": 4000 }));
        pipe.closed();
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        // A length no message of Discord's has: nothing is kept ready for it.
        pipe.raw(&[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        pipe.closed();
        let pipe = connections.recv_timeout(LONG).unwrap();
        pipe.greeted();
        pipe.send(op::FRAME, &ready());
        assert_eq!(pipe.shown(), 1);
    }
}
