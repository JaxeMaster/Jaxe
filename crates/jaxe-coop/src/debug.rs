//! A command port for development (`JAXE_COOP_DEBUG=1` or a port number;
//! off otherwise): text lines over TCP, on loopback only, answered from the
//! game's tick. It is how a test looks at and acts in the world without
//! anyone at the controls: where the player and the other player's ped are,
//! any native by name, a ped of any model, a teleport.
//!
//! One line in, one line out. `help` lists the commands (`game.rs` runs them).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 7791;
/// The game's tick answers within this, or the line is answered for it.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

type Asked = (String, Sender<String>);

pub struct Debug {
    asked: Mutex<VecDeque<Asked>>,
    pub addr: SocketAddr,
    /// Set by [`Debug::stop`]: the listener and the clients end.
    stopping: AtomicBool,
    /// The listener's thread, and each client's with its stream (to shut on stop).
    threads: Mutex<Vec<JoinHandle<()>>>,
    clients: Mutex<Vec<(TcpStream, JoinHandle<()>)>>,
}

/// The port `JAXE_COOP_DEBUG` asks for, if any.
pub fn port(value: Option<&str>) -> Option<u16> {
    match value.map(str::trim) {
        None | Some("" | "0" | "off") => None,
        Some("1" | "on") => Some(DEFAULT_PORT),
        Some(other) => other.parse().ok().filter(|&p| p != 0),
    }
}

impl Debug {
    /// Listens on 127.0.0.1 (never another address).
    pub fn start(port: u16) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let debug = Arc::new(Self {
            asked: Mutex::new(VecDeque::new()),
            addr: listener.local_addr()?,
            stopping: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
            clients: Mutex::new(Vec::new()),
        });
        let shared = debug.clone();
        let listening = std::thread::Builder::new()
            .name("jaxe-coop-debug".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if shared.stopping.load(Ordering::Acquire) {
                        return;
                    }
                    let Ok(kept) = stream.try_clone() else {
                        continue;
                    };
                    let client = shared.clone();
                    if let Ok(thread) = std::thread::Builder::new()
                        .name("jaxe-coop-debug-client".into())
                        .spawn(move || client.serve(stream))
                    {
                        let mut clients = shared.clients.lock().unwrap_or_else(|e| e.into_inner());
                        clients.retain(|(_, t)| !t.is_finished());
                        clients.push((kept, thread));
                    }
                }
            })?;
        debug
            .threads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(listening);
        Ok(debug)
    }

    /// Ends the listener and every client, and waits for their threads (before co-op's
    /// DLL is unloaded: none of its code may run after). The port is free again after.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        // Wakes the listener's accept.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
        for thread in std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner())) {
            let _ = thread.join();
        }
        // Lines waiting for the tick are answered no more: their clients go on.
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (stream, thread) in
            std::mem::take(&mut *self.clients.lock().unwrap_or_else(|e| e.into_inner()))
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            let _ = thread.join();
        }
    }

    fn serve(&self, stream: TcpStream) {
        let Ok(mut writer) = stream.try_clone() else {
            return;
        };
        // On Windows a receive already blocked on a duplicate socket can
        // outlive shutdown on the handle held by stop(). Check the stop
        // flag periodically without losing partial lines or split UTF-8.
        if stream
            .set_read_timeout(Some(Duration::from_millis(250)))
            .is_err()
        {
            return;
        }
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        while !self.stopping.load(Ordering::Acquire) {
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) if bytes.is_empty() => return,
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(_) => return,
            }
            let Ok(line) = std::str::from_utf8(&bytes) else {
                return;
            };
            let line = line.trim().to_owned();
            bytes.clear();
            if line.is_empty() {
                continue;
            }
            let (tx, rx) = channel();
            {
                let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
                if self.stopping.load(Ordering::Acquire) {
                    return;
                }
                asked.push_back((line, tx));
            }
            let answer = rx
                .recv_timeout(ANSWER_WITHIN)
                .unwrap_or_else(|_| "no answer: the game's tick is not running".to_owned());
            if writeln!(writer, "{}", answer.replace('\n', " | ")).is_err() {
                return;
            }
        }
    }

    /// The next line asked, with where its answer goes.
    pub fn next(&self) -> Option<Asked> {
        self.asked
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }
}

/// Sends `line` to the port and returns the answer (the client's side).
pub fn ask(port: u16, line: &str) -> std::io::Result<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(ANSWER_WITHIN + Duration::from_secs(2)))?;
    writeln!(stream, "{line}")?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    Ok(answer.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_as_a_port() {
        assert_eq!(port(None), None);
        assert_eq!(port(Some("off")), None);
        assert_eq!(port(Some("1")), Some(DEFAULT_PORT));
        assert_eq!(port(Some("7800")), Some(7800));
        assert_eq!(port(Some("no")), None);
    }

    #[test]
    fn a_stopped_port_frees_its_threads_and_its_port() {
        for _ in 0..3 {
            let debug = Debug::start(0).unwrap();
            let port = debug.addr.port();
            // A client connected and idle when the port stops.
            let idle = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            debug.stop();
            drop(idle);
            // The same port can be listened on again.
            let again = Debug::start(port).unwrap();
            again.stop();
        }
    }

    #[test]
    fn a_line_is_answered_by_whoever_takes_it() {
        let debug = Debug::start(0).unwrap();
        assert!(debug.addr.ip().is_loopback());
        let port = debug.addr.port();
        let taker = {
            let debug = debug.clone();
            std::thread::spawn(move || {
                loop {
                    if let Some((line, answer)) = debug.next() {
                        let _ = answer.send(format!("you said {line}\nsecond line"));
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            })
        };
        assert_eq!(
            ask(port, "  hello there ").unwrap(),
            "you said hello there | second line"
        );
        taker.join().unwrap();
    }
}
