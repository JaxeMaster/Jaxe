//! HTTPS GETs for mods, made by the host sockets helper ([`crate::host_sockets`]) on the
//! machine's network with curl, as Jaxe makes its own requests.
//!
//! The title hands the helper one request message ([`Get::encode`]) with one end of a socket pair
//! of its own attached. The helper answers on that socket: a head message (errno `i32`, status
//! `u32`, flags `u32`, body length `u64`, little-endian), then the body in messages of at most
//! [`CHUNK`] bytes. The title closing its end cancels the request: curl is stopped and nothing
//! more is sent.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::programs::{receive, send};

/// The most body bytes a request may keep.
pub const MOST_BODY: u64 = 16 << 20;
/// The longest URL.
pub const MOST_URL: usize = 8 << 10;
/// The most header bytes.
pub const MOST_HEADERS: usize = 16 << 10;
/// The longest a request may take.
pub const MOST_TIMEOUT_MS: u32 = 120_000;
/// The longest body message.
pub const CHUNK: usize = 64 << 10;

const TAG: [u8; 4] = *b"GET\0";
/// Tag, timeout, connect timeout, body cap, URL length, headers length.
const FIXED: usize = 4 + 4 + 4 + 8 + 4 + 4;
/// The longest request message.
pub const MOST_REQUEST: usize = FIXED + MOST_URL + MOST_HEADERS;
const HEAD: usize = 4 + 4 + 4 + 8;

/// The body was longer than the request's cap and is cut there.
pub const TRUNCATED: u32 = 1 << 0;

/// One GET.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Get {
    url: String,
    /// `Name: value` lines.
    headers: Vec<String>,
    timeout_ms: u32,
    connect_timeout_ms: u32,
    body_cap: u64,
}

impl Get {
    /// A GET of the `https://` `url` with `headers` (`Name: value` lines ended by `\r\n` or
    /// `\n`), giving up after `timeout_ms` in all and after `connect_timeout_ms` to resolve and
    /// connect (0: `timeout_ms`), keeping at most `body_cap` body bytes; `None` when any of them
    /// is out of bounds or not well formed.
    pub fn new(url: &str, headers: &str, timeout_ms: u32, connect_timeout_ms: u32, body_cap: u64) -> Option<Get> {
        let https = url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
        (https && url.len() > 8).then_some(())?;
        Get::any_scheme(url, headers, timeout_ms, connect_timeout_ms, body_cap)
    }

    fn any_scheme(url: &str, headers: &str, timeout_ms: u32, connect_timeout_ms: u32, body_cap: u64) -> Option<Get> {
        let connect_timeout_ms = if connect_timeout_ms == 0 { timeout_ms } else { connect_timeout_ms };
        let bounded = (1..=MOST_TIMEOUT_MS).contains(&timeout_ms)
            && (1..=timeout_ms).contains(&connect_timeout_ms)
            && (1..=MOST_BODY).contains(&body_cap)
            && url.len() <= MOST_URL
            && headers.len() <= MOST_HEADERS;
        if !bounded || !url.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let headers = headers
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .filter(|line| !line.is_empty())
            .map(|line| header_line(line).map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        Some(Get { url: url.to_owned(), headers, timeout_ms, connect_timeout_ms, body_cap })
    }

    /// The request message.
    pub fn encode(&self) -> Vec<u8> {
        let headers = self.headers.iter().fold(String::new(), |all, line| all + line + "\n");
        let mut out = Vec::with_capacity(FIXED + self.url.len() + headers.len());
        out.extend_from_slice(&TAG);
        out.extend_from_slice(&self.timeout_ms.to_le_bytes());
        out.extend_from_slice(&self.connect_timeout_ms.to_le_bytes());
        out.extend_from_slice(&self.body_cap.to_le_bytes());
        out.extend_from_slice(&(self.url.len() as u32).to_le_bytes());
        out.extend_from_slice(&(headers.len() as u32).to_le_bytes());
        out.extend_from_slice(self.url.as_bytes());
        out.extend_from_slice(headers.as_bytes());
        out
    }

    /// Whether `message` is a request message rather than another kind.
    pub fn is_request(message: &[u8]) -> bool {
        message.len() >= FIXED && message[..4] == TAG
    }

    /// The request in `message`, checked as [`Get::new`] checks it but for the scheme, which
    /// curl's protocols decide.
    pub fn decode(message: &[u8]) -> Option<Get> {
        if !Get::is_request(message) {
            return None;
        }
        let u32_at = |at: usize| u32::from_le_bytes(message[at..at + 4].try_into().unwrap());
        let body_cap = u64::from_le_bytes(message[12..20].try_into().unwrap());
        let (url_len, headers_len) = (u32_at(20) as usize, u32_at(24) as usize);
        if message.len() != FIXED.checked_add(url_len)?.checked_add(headers_len)? {
            return None;
        }
        let url = std::str::from_utf8(&message[FIXED..FIXED + url_len]).ok()?;
        let headers = std::str::from_utf8(&message[FIXED + url_len..]).ok()?;
        Get::any_scheme(url, headers, u32_at(4), u32_at(8), body_cap)
    }
}

/// `line` when it is `Name: value` with a token name and a value of no control bytes but tabs.
fn header_line(line: &str) -> Option<&str> {
    let (name, value) = line.split_once(':')?;
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    let name_ok = !name.is_empty() && name.bytes().all(token);
    let value_ok = value.bytes().all(|b| b == b'\t' || !b.is_ascii_control());
    (name_ok && value_ok).then_some(line)
}

/// What a GET came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// 0, or the errno it failed with.
    pub error: i32,
    /// The last HTTP status received; 0 when it failed.
    pub status: u32,
    /// [`TRUNCATED`].
    pub flags: u32,
    pub body: Vec<u8>,
}

impl Answer {
    fn failed(errno: i32) -> Answer {
        Answer { error: errno, status: 0, flags: 0, body: Vec::new() }
    }
}

/// How the helper runs curl.
pub struct Curl {
    pub program: &'static str,
    /// curl's `--proto` and `--proto-redir`.
    pub protocols: &'static str,
}

/// curl from the `PATH`, HTTPS only, redirects too.
pub const CURL: Curl = Curl { program: "curl", protocols: "=https" };

/// The errno for curl's exit `code`.
fn errno_of(code: i32) -> i32 {
    match code {
        3 => libc::EINVAL,
        5 | 6 => libc::EHOSTUNREACH,
        7 => libc::ECONNREFUSED,
        28 => libc::ETIMEDOUT,
        47 => libc::ELOOP,
        52 | 55 | 56 => libc::ECONNRESET,
        1 | 8 | 16 | 35 | 53 | 54 | 58 | 59 | 60 | 64 | 66 | 77 | 80 | 82 | 83 | 90 | 91 | 92 | 98 => libc::EPROTO,
        _ => libc::EIO,
    }
}

/// The status of the last response head in curl's dumped `heads` (one per redirect).
fn last_status(heads: &[u8]) -> Option<u32> {
    String::from_utf8_lossy(heads)
        .lines()
        .rfind(|line| line.starts_with("HTTP/"))
        .and_then(|line| line.split_whitespace().nth(1)?.parse().ok())
}

fn seconds(ms: u32) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// Makes `get` with `curl`; `None` once anything happens on `cancel`, the title's end, which
/// sends nothing: it closed.
pub fn run(curl: &Curl, get: &Get, cancel: RawFd) -> Option<Answer> {
    let mut child = match Command::new(curl.program)
        // `--globoff`: the URL is one request as written; curl would read `[..]`/`{..}` as globs.
        .args(["-q", "--silent", "--globoff", "--location", "--max-redirs", "10"])
        .args(["--proto", curl.protocols, "--proto-redir", curl.protocols])
        .args(["--connect-timeout", &seconds(get.connect_timeout_ms), "--max-time", &seconds(get.timeout_ms)])
        // No User-Agent unless the request gives one; the heads go to stderr as they come.
        .args(["--user-agent", "", "--dump-header", "/dev/stderr", "--header", "@-", "--url", &get.url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(Answer::failed(libc::ENOSYS)),
        Err(e) => return Some(Answer::failed(e.raw_os_error().unwrap_or(libc::EIO))),
    };
    if let Some(mut stdin) = child.stdin.take() {
        for line in &get.headers {
            let _ = writeln!(stdin, "{line}");
        }
    }
    let heads = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut heads = Vec::new();
            let _ = stderr.by_ref().take(1 << 20).read_to_end(&mut heads);
            heads
        })
    });
    let mut stdout = child.stdout.take()?;
    let mut body = Vec::new();
    let mut truncated = false;
    let mut cancelled = false;
    let mut ended = false;
    let give_up = Instant::now() + Duration::from_millis(u64::from(get.timeout_ms)) + Duration::from_secs(5);
    let mut buf = vec![0u8; CHUNK];
    loop {
        let left = give_up.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut fds = [
            libc::pollfd { fd: stdout.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: cancel, events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: `fds` lives for the call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, left.as_millis().min(i32::MAX as u128) as i32) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if fds[1].revents != 0 {
            cancelled = true;
            break;
        }
        if fds[0].revents == 0 {
            continue;
        }
        match stdout.read(&mut buf) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(n) => {
                body.extend_from_slice(&buf[..n]);
                if body.len() as u64 > get.body_cap {
                    body.truncate(get.body_cap as usize);
                    truncated = true;
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // Its output ended: it is done or about to be. Otherwise it is stopped.
    if !ended {
        let _ = child.kill();
    }
    let code = child.wait().ok().and_then(|status| status.code());
    let heads = heads.and_then(|reading| reading.join().ok()).unwrap_or_default();
    if cancelled {
        return None;
    }
    let status = last_status(&heads);
    Some(match (truncated, code, status) {
        (true, _, Some(status)) => Answer { error: 0, status, flags: TRUNCATED, body },
        (false, Some(0), Some(status)) => Answer { error: 0, status, flags: 0, body },
        (false, Some(0), None) => Answer::failed(libc::EPROTO),
        (false, Some(code), _) => Answer::failed(errno_of(code)),
        // Killed past its own time limit, or a body past the cap before any head.
        _ => Answer::failed(libc::ETIMEDOUT),
    })
}

/// Sends `answer` on `socket`, the title's end of the request.
pub fn send_answer(socket: RawFd, answer: &Answer) -> io::Result<()> {
    let mut head = [0u8; HEAD];
    head[..4].copy_from_slice(&answer.error.to_le_bytes());
    head[4..8].copy_from_slice(&answer.status.to_le_bytes());
    head[8..12].copy_from_slice(&answer.flags.to_le_bytes());
    head[12..].copy_from_slice(&(answer.body.len() as u64).to_le_bytes());
    send(socket, &head, None)?;
    for chunk in answer.body.chunks(CHUNK) {
        send(socket, chunk, None)?;
    }
    Ok(())
}

/// Reads an answer sent by [`send_answer`] from `socket`; an error when the other end closed
/// before it was all sent or sent something else.
pub fn receive_answer(socket: RawFd) -> io::Result<Answer> {
    let gone = || io::Error::new(io::ErrorKind::UnexpectedEof, "the request's answer was cut short");
    let mut head = [0u8; HEAD + 1];
    let (got, _) = receive(socket, &mut head, 0)?;
    if got != HEAD {
        return Err(gone());
    }
    let len = u64::from_le_bytes(head[12..HEAD].try_into().unwrap());
    if len > MOST_BODY {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "a body past the most a request keeps"));
    }
    let mut body = Vec::with_capacity(len as usize);
    let mut chunk = vec![0u8; CHUNK + 1];
    while (body.len() as u64) < len {
        let (got, _) = receive(socket, &mut chunk, 0)?;
        if got == 0 || got > CHUNK || body.len() as u64 + got as u64 > len {
            return Err(gone());
        }
        body.extend_from_slice(&chunk[..got]);
    }
    Ok(Answer {
        error: i32::from_le_bytes(head[..4].try_into().unwrap()),
        status: u32::from_le_bytes(head[4..8].try_into().unwrap()),
        flags: u32::from_le_bytes(head[8..12].try_into().unwrap()),
        body,
    })
}

#[cfg(test)]
pub(crate) fn plain_http(url: &str, headers: &str, timeout_ms: u32, body_cap: u64) -> Option<Get> {
    Get::any_scheme(url, headers, timeout_ms, 0, body_cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::programs::socket_pair;

    #[test]
    fn a_request_is_https_with_bounded_times_cap_and_well_formed_headers() {
        let ok = |url, headers, timeout, connect, cap| Get::new(url, headers, timeout, connect, cap).is_some();
        assert!(ok("https://example.org/x", "", 4000, 4000, 65536));
        assert!(ok("HTTPS://example.org/x", "Accept: a/b\r\nUser-Agent: X/1.0\r\n", 4000, 0, 1));
        let refused = [
            ("http", "http://example.org/x", "", 4000, 0, 64),
            ("no host", "https://", "", 4000, 0, 64),
            ("a space", "https://example.org/a b", "", 4000, 0, 64),
            ("no time", "https://example.org/", "", 0, 0, 64),
            ("past the longest time", "https://example.org/", "", MOST_TIMEOUT_MS + 1, 0, 64),
            ("connect past the whole", "https://example.org/", "", 1000, 1001, 64),
            ("no cap", "https://example.org/", "", 1000, 0, 0),
            ("past the most body", "https://example.org/", "", 1000, 0, MOST_BODY + 1),
            ("a header with no colon", "https://example.org/", "Accept", 1000, 0, 64),
            ("a header name with a space", "https://example.org/", "Bad Name: x", 1000, 0, 64),
            ("a lone carriage return", "https://example.org/", "A: x\ry", 1000, 0, 64),
        ];
        for (name, url, headers, timeout, connect, cap) in refused {
            assert!(!ok(url, headers, timeout, connect, cap), "{name}");
        }
        let long = format!("https://example.org/{}", "a".repeat(MOST_URL));
        assert!(!ok(&long, "", 1000, 0, 64), "a URL past the longest");
    }

    #[test]
    fn a_request_round_trips_and_a_message_of_another_kind_or_length_is_not_one() {
        let get = Get::new("https://example.org/r?a=1", "Accept: x\r\n\r\nUser-Agent: V/1\n", 4000, 2000, 99).unwrap();
        assert_eq!(get.headers, ["Accept: x", "User-Agent: V/1"]);
        assert_eq!(get.connect_timeout_ms, 2000);
        let message = get.encode();
        assert_eq!(Get::decode(&message), Some(get.clone()));
        assert!(Get::decode(&message[..message.len() - 1]).is_none());
        let mut longer = message.clone();
        longer.push(b'x');
        assert!(Get::decode(&longer).is_none());
        let mut other = message;
        other[0] = b'P';
        assert!(Get::decode(&other).is_none());
        assert!(!Get::is_request(&[0x34, 0x12, 0, 0, 8, 0, 0, 0]));
    }

    #[test]
    fn curls_exit_codes_and_heads_say_what_happened() {
        let cases = [
            (6, libc::EHOSTUNREACH),
            (7, libc::ECONNREFUSED),
            (28, libc::ETIMEDOUT),
            (35, libc::EPROTO),
            (60, libc::EPROTO),
            (47, libc::ELOOP),
            (56, libc::ECONNRESET),
            (1, libc::EPROTO),
            (99, libc::EIO),
        ];
        for (code, errno) in cases {
            assert_eq!(errno_of(code), errno, "curl {code}");
        }
        let heads = b"HTTP/1.1 302 Found\r\nLocation: /b\r\n\r\nHTTP/2 200\r\ncontent-type: x\r\n\r\n";
        assert_eq!(last_status(heads), Some(200));
        assert_eq!(last_status(b""), None);
        assert_eq!(seconds(4000), "4.000");
        assert_eq!(seconds(1), "0.001");
    }

    const PLAIN: Curl = Curl { program: "curl", protocols: "=http" };

    /// A server on 127.0.0.1 answering each connection with the next of `replies`, and the
    /// requests it read.
    fn server(replies: Vec<Vec<u8>>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        use std::io::BufRead;
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = io::BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    request.push_str(&line);
                }
                requests.push(request);
                let _ = (&stream).write_all(&reply);
            }
            requests
        });
        (port, serving)
    }

    fn reply(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn curl_gets_the_body_and_last_status_through_redirects_sending_only_the_given_headers() {
        let (port, serving) = server(vec![
            reply("302 Found", "Location: /final\r\n", b""),
            reply("404 Not Found", "", b"{\"message\":\"none\"}"),
        ]);
        let [_ours, theirs] = socket_pair().unwrap();
        let get = plain_http(&format!("http://127.0.0.1:{port}/first"), "User-Agent: V/0.9\r\nAccept: a/b\r\n", 5000, 1024).unwrap();
        let answer = run(&PLAIN, &get, theirs.as_raw_fd()).unwrap();
        assert_eq!(answer, Answer { error: 0, status: 404, flags: 0, body: b"{\"message\":\"none\"}".to_vec() });
        let requests = serving.join().unwrap();
        assert!(requests[0].starts_with("GET /first HTTP/1.1\r\n"), "{}", requests[0]);
        assert!(requests[1].starts_with("GET /final HTTP/1.1\r\n"), "{}", requests[1]);
        assert!(requests[0].contains("User-Agent: V/0.9\r\n") && requests[0].contains("Accept: a/b\r\n"));

        // No User-Agent unless given; brackets and braces are the URL's own, not curl globs.
        let (port, serving) = server(vec![reply("200 OK", "", b"x")]);
        let get = plain_http(&format!("http://127.0.0.1:{port}/q?f[x]=1&s={{a,b}}"), "", 5000, 1024).unwrap();
        assert_eq!(run(&PLAIN, &get, theirs.as_raw_fd()).unwrap().status, 200);
        let requests = serving.join().unwrap();
        assert!(requests[0].starts_with("GET /q?f[x]=1&s={a,b} HTTP/1.1\r\n"), "{}", requests[0]);
        assert!(!requests[0].to_ascii_lowercase().contains("user-agent"), "{}", requests[0]);
    }

    #[test]
    fn a_body_past_the_cap_is_cut_there_and_flagged_and_the_https_curl_refuses_plain_http() {
        let (port, serving) = server(vec![reply("200 OK", "", &[7u8; 5000])]);
        let [_ours, theirs] = socket_pair().unwrap();
        let get = plain_http(&format!("http://127.0.0.1:{port}/"), "", 5000, 100).unwrap();
        let answer = run(&PLAIN, &get, theirs.as_raw_fd()).unwrap();
        assert_eq!((answer.error, answer.status, answer.flags), (0, 200, TRUNCATED));
        assert_eq!(answer.body, [7u8; 100]);
        serving.join().unwrap();

        // The helper's own curl speaks HTTPS alone.
        let get = plain_http("http://127.0.0.1:9/", "", 5000, 100).unwrap();
        assert_eq!(run(&CURL, &get, theirs.as_raw_fd()).unwrap().error, libc::EPROTO);
    }

    #[test]
    fn nothing_listening_is_refused_and_closing_the_titles_end_cancels_at_once() {
        let [ours, theirs] = socket_pair().unwrap();
        let closed = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let get = plain_http(&format!("http://127.0.0.1:{port}/"), "", 5000, 100).unwrap();
        assert_eq!(run(&PLAIN, &get, theirs.as_raw_fd()).unwrap().error, libc::ECONNREFUSED);

        // A server that never answers: the request waits until the title's end closes.
        let silent = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = silent.local_addr().unwrap().port();
        let get = plain_http(&format!("http://127.0.0.1:{port}/"), "", 60_000, 100).unwrap();
        let start = Instant::now();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(ours);
        });
        assert_eq!(run(&PLAIN, &get, theirs.as_raw_fd()), None);
        assert!(start.elapsed() < Duration::from_secs(10));
        closing.join().unwrap();
        drop(silent);
    }

    #[test]
    fn a_server_too_slow_for_the_time_given_times_out() {
        let silent = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = silent.local_addr().unwrap().port();
        let [_ours, theirs] = socket_pair().unwrap();
        let get = plain_http(&format!("http://127.0.0.1:{port}/"), "", 300, 100).unwrap();
        assert_eq!(run(&PLAIN, &get, theirs.as_raw_fd()).unwrap().error, libc::ETIMEDOUT);
    }

    #[test]
    fn an_answer_of_many_chunks_arrives_whole_and_a_cut_one_is_an_error() {
        let [a, b] = socket_pair().unwrap();
        let body: Vec<u8> = (0..CHUNK * 2 + 10).map(|i| i as u8).collect();
        let answer = Answer { error: 0, status: 200, flags: TRUNCATED, body };
        let sent = answer.clone();
        let sending = std::thread::spawn(move || send_answer(a.as_raw_fd(), &sent).unwrap());
        assert_eq!(receive_answer(b.as_raw_fd()).unwrap(), answer);
        sending.join().unwrap();

        let [a, b] = socket_pair().unwrap();
        let mut head = [0u8; HEAD];
        head[12..].copy_from_slice(&10u64.to_le_bytes());
        send(a.as_raw_fd(), &head, None).unwrap();
        send(a.as_raw_fd(), &[1, 2, 3], None).unwrap();
        drop(a);
        assert!(receive_answer(b.as_raw_fd()).is_err());
    }
}
