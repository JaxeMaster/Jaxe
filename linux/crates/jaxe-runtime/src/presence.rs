//! The Discord status: Jaxe on the player's Discord profile and how long the session has run, as the Windows
//! launcher shows it. It talks to the Discord app over its local socket; with Discord closed it waits and tries again.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

/// Jaxe's own Discord application, whose name Discord shows after "Playing", and its picture there: `$DiscordAppId`
/// and `$DiscordAssetKey` in `release/jaxe.ps1`.
const CLIENT_ID: &str = "1583664084044353639";
const PICTURE: &str = "jaxe";
/// Discord takes about five activity updates in 20 s; one every 15 s stays well under.
const SEND_EVERY: Duration = Duration::from_secs(15);

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
/// Discord closing the connection, e.g. for a client id it refuses.
const OP_CLOSE: u32 = 2;

pub(crate) fn start() {
    let activity = activity(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()));
    let spawned = std::thread::Builder::new().name("jaxe discord".into()).spawn(move || {
        let mut discord: Option<UnixStream> = None;
        loop {
            // Sent again every time: Discord may have been closed and opened since.
            discord = discord.or_else(connect).and_then(|mut stream| match set_activity(&mut stream, &activity) {
                Ok(()) => Some(stream),
                Err(why) => {
                    tracing::debug!(%why, "discord: lost the connection");
                    None
                }
            });
            std::thread::sleep(SEND_EVERY);
        }
    });
    match spawned {
        Ok(_) => tracing::info!("discord: status on"),
        Err(why) => tracing::warn!(%why, "discord: status off: no thread"),
    }
}

fn activity(started: u64) -> serde_json::Value {
    json!({
        "details": "In game",
        "state": "Playing",
        "assets": { "large_image": PICTURE, "large_text": "Jaxe" },
        "timestamps": { "start": started },
    })
}

/// The sockets the Discord app listens on: native, Flatpak and Snap installs.
fn sockets() -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain([PathBuf::from("/tmp")])
        .collect();
    let mut found = Vec::new();
    for root in roots {
        for sub in ["", "app/com.discordapp.Discord", "app/dev.vencord.Vesktop", "snap.discord"] {
            for i in 0..10 {
                found.push(root.join(sub).join(format!("discord-ipc-{i}")));
            }
        }
    }
    found
}

fn connect() -> Option<UnixStream> {
    for path in sockets() {
        let Ok(mut stream) = UnixStream::connect(&path) else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let hello = json!({ "v": 1, "client_id": CLIENT_ID });
        if send(&mut stream, OP_HANDSHAKE, &hello).is_ok() && receive(&mut stream).is_ok() {
            tracing::info!("discord: connected");
            return Some(stream);
        }
    }
    None
}

fn set_activity(stream: &mut UnixStream, activity: &serde_json::Value) -> std::io::Result<()> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let message = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": nonce.to_string(),
    });
    send(stream, OP_FRAME, &message)?;
    receive(stream).map(drop)
}

/// A frame: op and length as little-endian u32, then the JSON.
fn frame(op: u32, body: &serde_json::Value) -> Vec<u8> {
    let body = body.to_string();
    let mut bytes = Vec::with_capacity(8 + body.len());
    bytes.extend_from_slice(&op.to_le_bytes());
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn send(stream: &mut UnixStream, op: u32, body: &serde_json::Value) -> std::io::Result<()> {
    stream.write_all(&frame(op, body))
}

fn receive(stream: &mut UnixStream) -> std::io::Result<Vec<u8>> {
    let mut head = [0u8; 8];
    stream.read_exact(&mut head)?;
    let op = u32::from_le_bytes(head[..4].try_into().expect("4 bytes"));
    let len = u32::from_le_bytes(head[4..].try_into().expect("4 bytes")) as usize;
    if len > 1 << 20 {
        return Err(std::io::Error::other("discord sent an oversized frame"));
    }
    let mut body = vec![0; len];
    stream.read_exact(&mut body)?;
    if op == OP_CLOSE {
        return Err(std::io::Error::other(String::from_utf8_lossy(&body).into_owned()));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_carry_op_and_length_little_endian() {
        assert_eq!(frame(1, &json!({})), [1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
    }

    #[test]
    fn discord_gets_jaxes_status_and_its_refusal_ends_the_connection() {
        let (mut ours, mut discord) = UnixStream::pair().unwrap();
        discord.write_all(&frame(OP_FRAME, &json!({}))).unwrap();
        set_activity(&mut ours, &activity(1_700_000_000)).unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&receive(&mut discord).unwrap()).unwrap();
        assert_eq!(sent["cmd"], "SET_ACTIVITY");
        assert_eq!(
            sent["args"]["activity"],
            json!({
                "details": "In game",
                "state": "Playing",
                "assets": { "large_image": "jaxe", "large_text": "Jaxe" },
                "timestamps": { "start": 1_700_000_000 },
            })
        );

        discord.write_all(&frame(OP_CLOSE, &json!({ "message": "Invalid Client ID" }))).unwrap();
        assert!(set_activity(&mut ours, &activity(0)).unwrap_err().to_string().contains("Invalid Client ID"));
    }
}
