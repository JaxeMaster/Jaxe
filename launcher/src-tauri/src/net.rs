//! Requests and downloads. HTTPS only, through the system's own TLS and certificates. Parts are after `fetch.rs` of the
//! vicity launcher (GPL-3.0-or-later).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::files::sha256;
use crate::text;
use crate::ui::{Done, Ui};

/// What this launcher calls itself to servers.
pub const USER_AGENT: &str = concat!("jaxe-launcher/", env!("CARGO_PKG_VERSION"));

/// The most a page or an answer may have; downloads have no such limit.
const LARGEST_ANSWER: u64 = 16 << 20;

/// Plain HTTP is only for a test's own server.
fn is_allowed(url: &str) -> bool {
    url.starts_with("https://") || (cfg!(debug_assertions) && url.starts_with("http://127.0.0.1:"))
}

/// What asks `url`, or an error for an address that is not allowed; a redirect may only lead to HTTPS as well. `seconds`
/// is the limit for the answer to begin, not for the whole download, so a large file still arrives over a slow line. The
/// same as `Invoke-WebRequest -TimeoutSec`.
pub fn agent(url: &str, seconds: u64) -> io::Result<Agent> {
    if !is_allowed(url) {
        return Err(io::Error::other(format!("not an allowed address: {url}")));
    }
    let secure = url.starts_with("https://");
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent = Agent::config_builder()
        .tls_config(tls)
        .https_only(secure)
        .max_redirects(if secure { 10 } else { 0 })
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(seconds)))
        .timeout_per_read(Some(Duration::from_secs(120)))
        .user_agent(USER_AGENT)
        .build()
        .new_agent();
    Ok(agent)
}

pub fn get_text(url: &str, seconds: u64) -> io::Result<String> {
    let mut answer = agent(url, seconds)?
        .get(url)
        .call()
        .map_err(io::Error::other)?;
    let body = answer.body_mut().with_config().limit(LARGEST_ANSWER);
    body.read_to_string().map_err(io::Error::other)
}

pub fn get_json(url: &str, seconds: u64) -> io::Result<Value> {
    serde_json::from_str(&get_text(url, seconds)?).map_err(io::Error::other)
}

/// Downloads to `to` with progress. A file that is already there stays until the new one is complete.
pub fn download(ui: &dyn Ui, name: &str, url: &str, to: &Path, seconds: u64) -> Done {
    fetch(ui, name, url, to, seconds, u64::MAX, |_| Ok(()))
}

/// `is_right` sees the complete file before it takes the place of `to`. One with more than `most` bytes is refused.
fn fetch(
    ui: &dyn Ui,
    name: &str,
    url: &str,
    to: &Path,
    seconds: u64,
    most: u64,
    is_right: impl Fn(&Path) -> Done,
) -> Done {
    let agent = agent(url, seconds)?;
    ui.step(text!("app.download", name), None);
    let request = agent.get(url);
    // A release's file by its number in GitHub's API is only sent as a file when asked for one.
    let request = match url.contains("/releases/assets/") {
        true => request.header("Accept", "application/octet-stream"),
        false => request,
    };
    let mut answer = request.call().map_err(io::Error::other)?;
    let total = answer.body().content_length().filter(|n| *n > 0);
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let result = (|| {
        let mut file = File::create(&part)?;
        let mut body = answer.body_mut().with_config().limit(u64::MAX).reader();
        let mut buffer = vec![0; 64 << 10];
        let (mut done, mut told) = (0u64, Instant::now());
        loop {
            ui.check()?;
            let n = match body.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            done += n as u64;
            if done > most {
                return Err(text!("app.wrongFile", name).into());
            }
            file.write_all(&buffer[..n])?;
            if told.elapsed() > Duration::from_millis(150) {
                told = Instant::now();
                ui.step(
                    text!("app.download", name),
                    total.map(|t| done as f64 / t as f64),
                );
            }
        }
        if total.is_some_and(|t| t != done) {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        file.sync_all()?;
        drop(file);
        is_right(&part)?;
        Ok(fs::rename(&part, to)?)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// `download` of the file with this SHA-256, which has at most `most` bytes.
pub fn download_sized(
    ui: &dyn Ui,
    name: &str,
    url: &str,
    sha: &str,
    most: u64,
    to: &Path,
    seconds: u64,
) -> Done {
    fetch(ui, name, url, to, seconds, most, |file| {
        match sha256(file)?.eq_ignore_ascii_case(sha) {
            true => Ok(()),
            false => Err(text!("app.wrongFile", name).into()),
        }
    })
}

/// `download` from the first of `urls` that has the file with this SHA-256.
pub fn download_checked(
    ui: &dyn Ui,
    name: &str,
    urls: &[&str],
    sha: &str,
    to: &Path,
    seconds: u64,
) -> Done {
    let mut last = Err(io::Error::from(io::ErrorKind::NotFound).into());
    for url in urls {
        last = download_sized(ui, name, url, sha, u64::MAX, to, seconds);
        ui.check()?;
        if last.is_ok() {
            break;
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::TempDir;
    use crate::ui::{Script, Stop};
    use std::net::TcpListener;

    /// Answers each request with the next of `bodies`.
    fn server(bodies: Vec<&'static str>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for body in bodies {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all((head + body).as_bytes()).unwrap();
            }
        });
        address
    }

    #[test]
    fn a_download_must_be_the_expected_file() {
        let dir = TempDir::new("net").unwrap();
        let to = dir.path().join("x.zip");
        let url = server(vec!["wrong", "right"]);
        let sha = "27042f4e6eca7d0b2a7ee4026df2ecfa51d3339e6d122aa099118ecd8563bad9";
        let ui = Script::default();
        assert_eq!(
            download_checked(&ui, "x", &[&url], sha, &to, 5),
            Err(text!("app.wrongFile", "x").into())
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        download_checked(&ui, "x", &[&url], sha, &to, 5).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"right");
        let url = server(vec!["wrong"]);
        assert!(download_checked(&ui, "x", &[&url], sha, &to, 5).is_err());
        assert_eq!(fs::read(&to).unwrap(), b"right", "the good file is lost");
    }

    #[test]
    fn a_redirect_does_not_lead_to_plain_http() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for answer in [
                format!("302 Found\r\nLocation: http://localhost:{port}/\r\nContent-Length: 0"),
                "200 OK\r\nContent-Length: 8".to_owned(),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let answer = format!("HTTP/1.1 {answer}\r\nConnection: close\r\n\r\nfollowed");
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        let answer = get_text(&format!("http://127.0.0.1:{port}/"), 5);
        assert!(answer.is_ok_and(|text| text.is_empty()));
    }

    #[test]
    fn only_https_is_asked_and_giving_up_leaves_no_file() {
        assert!(get_text("http://example.com/", 1).is_err());
        assert!(get_text("file:///etc/passwd", 1).is_err());
        let dir = TempDir::new("net-stop").unwrap();
        let ui = Script::default();
        ui.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let url = server(vec!["body"]);
        let to = dir.path().join("x");
        assert_eq!(download(&ui, "x", &url, &to, 5), Err(Stop::Cancelled));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(get_text(&server(vec!["text"]), 5).unwrap(), "text");
    }
}
