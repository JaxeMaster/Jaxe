//! The report relay (tools/report-relay): how it is asked, and `Send-Report`. No error here carries an address, a key
//! or a body: only words.

use std::fs;
use std::io::{self, Cursor, Read};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock, OnceLock};
use std::thread;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value, json};
use ureq::{Agent, SendBody};

use super::bundle::{Bundle, Size};
use super::headline::{Context, Headline, Session, context, headline};
use super::pattern;
use crate::hardware::Hardware;
use crate::net;
use crate::text;
use crate::text::Text;
use crate::ui::Ui;

/// `$BuiltinReportUrl`.
const BUILTIN: &str = "https://jaxe-report-relay.jaxe-reports.workers.dev/v1/report";
/// No answer of the relay is longer.
const LARGEST_ANSWER: u64 = 64 << 10;
/// The relay takes 2 MB with everything around the zip.
const LARGEST_ZIP: u64 = 1900 << 10;
/// How often a wait looks whether the player gave up.
pub const LOOK: Duration = Duration::from_millis(100);
/// The most of a report that goes out between two looks at that.
const PART: usize = 16 << 10;

/// Words of the launcher's own. With a space, so that no relay can say them.
pub const GIVEN_UP: &str = "given up";
pub const LOGIN_ENDED: &str = "login ended";

/// Where reports and logins go.
#[derive(Clone, Debug)]
pub struct Relay {
    /// `$ReportUrl`.
    pub reports: String,
    /// The built-in one, the only one that ever gets a tester's key.
    pub builtin: String,
}

impl Relay {
    /// The built-in relay, or for reports the one in `JAXE_REPORT_URL`.
    pub fn find() -> Self {
        // A test that forgets to name its own server must not reach the real one.
        let builtin = if cfg!(test) {
            "http://127.0.0.1:1/v1/report"
        } else {
            BUILTIN
        };
        let own = std::env::var("JAXE_REPORT_URL").ok().filter(|url| {
            url.get(..8)
                .is_some_and(|start| start.eq_ignore_ascii_case("https://"))
        });
        // The network layer wants the scheme in lower case.
        let own = own.map(|url| format!("https://{}", &url[8..]));
        Self {
            reports: own.unwrap_or_else(|| builtin.to_owned()),
            builtin: builtin.to_owned(),
        }
    }

    /// An address of the login, which is beside the built-in one for reports.
    pub fn login(&self, path: &str) -> String {
        format!("{}{path}", self.builtin.trim_end_matches("/v1/report"))
    }

    /// The key as a report may carry it: only to the built-in relay.
    pub fn key<'a>(&self, key: &'a str) -> Option<&'a str> {
        Some(key.trim()).filter(|key| !key.is_empty() && self.reports == self.builtin)
    }
}

/// What the relay takes as a version. It refuses others.
pub fn version(install: &str) -> &str {
    static VERSION: LazyLock<Regex> = pattern!("^[A-Za-z0-9_.+-]{1,32}$");
    if VERSION.is_match(install) {
        install
    } else {
        "unknown"
    }
}

/// Who won: the last bytes of a report, or the player who gave up before them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Out,
    GivenUp,
}

/// What is sent: the kind of the content, a header with the key, the content.
#[derive(Default)]
pub struct Body {
    pub kind: String,
    pub key: Option<String>,
    pub content: Vec<u8>,
    end: Arc<OnceLock<End>>,
}

impl Body {
    pub fn new(kind: &str, content: Vec<u8>) -> Self {
        Self {
            kind: kind.to_owned(),
            content,
            ..Self::default()
        }
    }
}

/// Reads a content as long as the player has not given up. Its last part is never read after that, so what was given
/// up in time cannot arrive.
struct Upload {
    content: Cursor<Vec<u8>>,
    end: Arc<OnceLock<End>>,
}

impl Read for Upload {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.content.get_ref().len() - self.content.position() as usize;
        let part = left.min(buffer.len()).min(PART);
        let end = if part == left {
            Some(self.end.get_or_init(|| End::Out))
        } else {
            self.end.get()
        };
        if end == Some(&End::GivenUp) {
            return Err(io::Error::other(GIVEN_UP));
        }
        self.content.read(&mut buffer[..part])
    }
}

/// One call to the relay. Its answer when that says `ok`, otherwise a word: its own, `timeout`, `offline` or `http 503`.
/// `version` is the install's, `seconds` is for all of it.
pub fn call(url: &str, version: &str, seconds: u64, body: Option<Body>) -> Result<Value, String> {
    let agent = net::agent(url, seconds).map_err(|_| "offline".to_owned())?;
    call_with(&agent, url, version, seconds, body)
}

pub fn call_with(
    agent: &Agent,
    url: &str,
    version: &str,
    seconds: u64,
    body: Option<Body>,
) -> Result<Value, String> {
    let word = |error: ureq::Error| match error {
        ureq::Error::Timeout(_) => "timeout".to_owned(),
        _ => "offline".to_owned(),
    };
    let user_agent = format!("jaxe-launcher/{version}");
    // A redirect is not followed: it would take the key along.
    let answer = match body {
        None => agent
            .get(url)
            .header("User-Agent", user_agent)
            .config()
            .timeout_global(Some(Duration::from_secs(seconds)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .call(),
        Some(body) => {
            let mut request = agent
                .post(url)
                .header("User-Agent", user_agent)
                .header("Content-Type", body.kind)
                .header("Content-Length", body.content.len());
            if let Some(key) = body.key {
                request = request.header("X-Jaxe-Tester", key);
            }
            let upload = Upload {
                content: Cursor::new(body.content),
                end: body.end,
            };
            request
                .config()
                .timeout_global(Some(Duration::from_secs(seconds)))
                .http_status_as_error(false)
                .max_redirects(0)
                .build()
                .send(SendBody::from_owned_reader(upload))
        }
    };
    let mut answer = answer.map_err(word)?;
    let status = answer.status();
    let bytes = answer
        .body_mut()
        .with_config()
        .limit(LARGEST_ANSWER)
        .read_to_vec();
    let bytes = match bytes {
        Err(ureq::Error::BodyExceedsLimit(_)) => vec![],
        bytes => bytes.map_err(word)?,
    };
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if status.is_success() && answer["ok"] == json!(true) {
        return Ok(answer);
    }
    // It is shown to the player and kept in a log, so only a plain word is one.
    static WORD: LazyLock<Regex> = pattern!("^[a-z_]{1,32}$");
    Err(match answer["error"].as_str() {
        Some(error) if WORD.is_match(error) => error.to_owned(),
        _ => format!("http {}", status.as_u16()),
    })
}

/// `Invoke-ReportUpload` from the request on: whether the relay knows the crash already, or a word about what went
/// wrong. The player can give up until the last of the report is out. After that only the answer tells whether it
/// arrived.
pub fn send(ui: &dyn Ui, relay: &Relay, version: &str, report: Body) -> Result<bool, String> {
    if ui.cancelled() {
        return Err(GIVEN_UP.to_owned());
    }
    let (url, version) = (relay.reports.clone(), version.to_owned());
    let end = report.end.clone();
    let (done, answer) = channel();
    // A line that hangs must not hold the player. What is given up ends by itself, without the rest of the report.
    thread::spawn(move || done.send(call(&url, &version, 25, Some(report))));
    let mut told = false;
    loop {
        match answer.recv_timeout(LOOK) {
            Ok(answer) => return answer.map(|answer| answer["duplicate"] == json!(true)),
            Err(RecvTimeoutError::Disconnected) => return Err("unknown".to_owned()),
            Err(RecvTimeoutError::Timeout) if ui.cancelled() && !told => {
                if *end.get_or_init(|| End::GivenUp) == End::GivenUp {
                    return Err(GIVEN_UP.to_owned());
                }
                ui.step(text!("reports.alreadyOut"), None);
                told = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// What a report is about.
pub enum About<'a> {
    Feedback(&'a str),
    Crash {
        session: &'a Session,
        /// For an end that only its exit code shows: no earlier crash may give it its name.
        exit: Option<&'a str>,
    },
}

/// The first part of `Invoke-ReportUpload`: a report with everything in it but the key. `stopped`: the player gave up.
pub fn report(
    about: &About,
    with_logs: bool,
    bundle: &Bundle,
    hardware: &Hardware,
    version: &str,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Body> {
    let facts = facts(about, bundle, hardware, version)?;
    let session = match about {
        About::Crash { session, .. } => Some(*session),
        About::Feedback(_) => None,
    };
    let zip = if with_logs {
        zip(bundle, session, stopped)?
    } else {
        None
    };
    let mut random = [0; 16];
    super::random(&mut random)?;
    let boundary = format!("jaxe{:032x}", u128::from_le_bytes(random));
    let content = form(&boundary, &Value::Object(facts).to_string(), zip.as_deref());
    let kind = format!("multipart/form-data; boundary={boundary}");
    Ok(Body::new(&kind, content))
}

/// A tester's key, typed into an earlier launcher or from a login.
pub fn is_key(key: &str) -> bool {
    static KEY: LazyLock<Regex> = pattern!("^jxt_[A-Za-z0-9_-]{16,100}$");
    KEY.is_match(key)
}

/// The part `meta` of the report.
fn facts(
    about: &About,
    bundle: &Bundle,
    hardware: &Hardware,
    version: &str,
) -> io::Result<Map<String, Value>> {
    let settings = bundle.settings;
    let mut now = Context {
        version: version.to_owned(),
        engine: String::new(),
        profile: settings.get("Profile").to_owned(),
        mode: String::new(),
        started: String::new(),
        cpu: hardware.cpu.clone(),
        gpu: hardware.gpu.clone(),
        ram_gb: hardware.ram_gb,
        vram_gb: hardware.vram_gb,
    };
    let (kind, message, head) = match about {
        About::Feedback(words) => ("feedback", bundle.shield.text(words), Headline::default()),
        About::Crash { session, exit } => {
            now = context(session, &bundle.logs, hardware, &bundle.shield);
            let head = match exit {
                Some(exit) => Headline {
                    summary: (*exit).to_owned(),
                    signature: String::new(),
                },
                None => {
                    let crashes = bundle.title.as_ref().map(|title| title.join("crashes.log"));
                    headline(session, &now, crashes.as_deref(), &bundle.shield)?
                }
            };
            ("crash", String::new(), head)
        }
    };
    let facts = json!({
        "kind": kind,
        "version": now.version,
        "gpu": now.gpu,
        "cpu": now.cpu,
        "vram_gb": now.vram_gb,
        "ram_gb": now.ram_gb,
        "os": windows_version(),
        "profile": now.profile,
        "lang": settings.get("Language"),
        "signature": head.signature,
        "summary": head.summary,
        "message": message,
    });
    let Value::Object(mut facts) = facts else {
        unreachable!("it is written as an object")
    };
    if kind == "crash" {
        for (name, value) in [
            ("launcher_version", version),
            ("engine_sha256", &now.engine),
            ("run_mode", &now.mode),
            ("started_utc", &now.started),
        ] {
            facts.insert(name.to_owned(), json!(value));
        }
    }
    Ok(facts)
}

/// The logs, their ends shorter until the zip fits. Nothing when even that is too much.
fn zip(
    bundle: &Bundle,
    session: Option<&Session>,
    stopped: &dyn Fn() -> bool,
) -> io::Result<Option<Vec<u8>>> {
    for characters in [400_000, 120_000, 30_000] {
        let Some(zip) = bundle.make(Size::Send(characters), session, stopped)? else {
            break;
        };
        if fs::metadata(&zip.0)?.len() <= LARGEST_ZIP {
            return fs::read(&zip.0).map(Some);
        }
    }
    Ok(None)
}

/// The content of `multipart/form-data`, with the names in quotes and the boundary without, which every server reads.
fn form(boundary: &str, facts: &str, zip: Option<&[u8]>) -> Vec<u8> {
    let mut form = format!(
        "--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Disposition: form-data; name=\"meta\"\r\n\r\n{facts}\r\n"
    )
    .into_bytes();
    if let Some(zip) = zip {
        form.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Type: application/zip\r\n\
                 Content-Disposition: form-data; name=\"logs\"; filename=\"logs.zip\"\r\n\r\n"
            )
            .as_bytes(),
        );
        form.extend_from_slice(zip);
        form.extend_from_slice(b"\r\n");
    }
    form.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    form
}

/// `[Environment]::OSVersion.Version`.
#[cfg(windows)]
fn windows_version() -> String {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: a structure of numbers whose size is set, as the call needs.
    let version = unsafe {
        let mut version: OSVERSIONINFOW = std::mem::zeroed();
        version.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        RtlGetVersion(&mut version);
        version
    };
    format!(
        "{}.{}.{}.0",
        version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
    )
}

#[cfg(not(windows))]
fn windows_version() -> String {
    std::env::consts::OS.to_owned()
}

/// `Get-ReportResultText`.
pub fn result_text(result: &Result<bool, String>) -> Vec<Text> {
    let word = match result {
        Ok(true) => return vec![text!("reports.duplicate")],
        Ok(false) => return vec![text!("msg.reportSent")],
        Err(word) => word.as_str(),
    };
    vec![match word {
        "prepare" => text!("msg.reportPrepare"),
        "timeout" => text!("msg.reportTimeout"),
        "rate_limited" => text!("msg.reportRate"),
        "bad_tester_key" => text!("reports.badKey"),
        LOGIN_ENDED => text!("reports.loginEnded"),
        GIVEN_UP => text!("reports.notSent"),
        "daily_limit" => {
            let mut lines = vec![text!("msg.reportBusy")];
            lines.extend(reset_time().map(|time| text!("msg.reportReset", &time)));
            return lines;
        }
        _ => text!("msg.reportFail", word),
    }]
}

/// The next 00:00 UTC on this PC's clock.
fn reset_time() -> Option<String> {
    let tomorrow = chrono::Utc::now().date_naive().succ_opt()?;
    let reset = tomorrow.and_hms_opt(0, 0, 0)?.and_utc();
    let local = reset.with_timezone(&chrono::Local);
    Some(local.format("%Y-%m-%d %H:%M").to_string())
}
