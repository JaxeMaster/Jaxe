//! The project's releases: what GitHub says about them, which of them are full packages of the launcher, and their
//! order.

use std::fmt;
use std::io;
use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Local};
use regex::Regex;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use ureq::RequestBuilder;
use ureq::typestate::WithoutBody;

use crate::net;
use crate::text;
use crate::text::Arg;

/// On GitHub: where updates are checked for and downloaded from.
pub const PROJECT: &str = "JaxeMaster/Jaxe";
const GITHUB: &str = "https://github.com/JaxeMaster/Jaxe/";
/// The same project on the server that is asked when GitHub does not answer.
const BACKUP: &str = "https://git.gtahub.st/MrEikka/jaxe/";
const SUMS: &str = "SHA256SUMS.txt";
/// How many releases GitHub gives at once.
const PER_PAGE: usize = 100;
const LARGEST_ANSWER: u64 = 16 << 20;

/// A `[version]`: two to four numbers. A missing one is less than 0, so 1.0 comes before 1.0.0.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(Vec<u32>);

impl Version {
    /// `ConvertTo-Version`: the numbers a text begins with.
    pub fn parse(text: &str) -> Option<Self> {
        static NUMBERS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)^v?([0-9]+(?:\.[0-9]+){1,3})").expect("valid"));
        let parts = NUMBERS.captures(text)?.get(1)?.as_str().split('.');
        let number = |part: &str| part.parse().ok().filter(|n| *n <= i32::MAX as u32);
        parts.map(number).collect::<Option<_>>().map(Self)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let parts: Vec<_> = self.0.iter().map(u32::to_string).collect();
        f.write_str(&parts.join("."))
    }
}

/// A field that is missing or `null` is an empty one.
fn or_empty<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
    value: D,
) -> Result<T, D::Error> {
    Ok(Option::deserialize(value)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Asset {
    #[serde(deserialize_with = "or_empty")]
    pub name: String,
    #[serde(deserialize_with = "or_empty", rename = "browser_download_url")]
    pub url: String,
    #[serde(deserialize_with = "or_empty")]
    pub size: u64,
    /// `sha256:<hash>`. Only GitHub's own answers have it.
    #[serde(deserialize_with = "or_empty")]
    pub digest: String,
}

impl Asset {
    /// The SHA-256 of `digest`, when it is one.
    pub fn sha(&self) -> Option<&str> {
        let (kind, hash) = self.digest.split_once(':')?;
        let is_hash = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        (kind.eq_ignore_ascii_case("sha256") && is_hash).then_some(hash)
    }

    pub fn is_from_backup(&self) -> bool {
        self.url.starts_with(BACKUP)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Release {
    #[serde(deserialize_with = "or_empty")]
    pub tag_name: String,
    #[serde(deserialize_with = "or_empty")]
    pub name: String,
    #[serde(deserialize_with = "or_empty")]
    pub body: String,
    #[serde(deserialize_with = "or_empty")]
    pub published_at: String,
    #[serde(deserialize_with = "or_empty")]
    draft: bool,
    #[serde(deserialize_with = "or_empty")]
    prerelease: bool,
    #[serde(deserialize_with = "or_empty")]
    pub assets: Vec<Asset>,
}

/// The number in the tag of a launcher release, `v2026.12.24.1`. The first one was called `jaxe-v...`.
fn number_of(tag: &str) -> Option<&str> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:jaxe-)?v([0-9]+(?:\.[0-9]+){1,3})$").expect("valid"));
    let number = TAG.captures(tag)?.get(1)?.as_str();
    Version::parse(number).map(|_| number)
}

/// The full package of a release.
#[derive(Clone, Copy, Debug)]
pub struct Package<'a> {
    pub number: &'a str,
    pub asset: &'a Asset,
}

impl Release {
    /// `Get-LauncherPackage`: GitHub also has engines, logs and Linux builds as releases, so the package must be named
    /// after the tag and come from that release. `catalog`: only with what Switch Version needs, from GitHub alone;
    /// without it, one from the backup server will do, which is checked against its `SHA256SUMS.txt`.
    pub fn package(&self, catalog: bool) -> Option<Package<'_>> {
        if self.draft || self.prerelease {
            return None;
        }
        let number = number_of(&self.tag_name)?;
        let name = format!("jaxe-v{number}.zip");
        let mut files = self
            .assets
            .iter()
            .filter(|asset| asset.name.eq_ignore_ascii_case(&name));
        let asset = files.next().filter(|asset| asset.name == name)?;
        if files.next().is_some() {
            return None;
        }
        let path = format!("releases/download/{}/{name}", self.tag_name);
        let is_at = |project: &str| asset.url.strip_prefix(project) == Some(&path);
        let right = match catalog {
            true => is_at(GITHUB) && asset.size > 0 && asset.sha().is_some(),
            false => is_at(GITHUB) || is_at(BACKUP),
        };
        right.then_some(Package { number, asset })
    }

    /// Where the release has its list of checksums, if it has one: beside the package, whatever the server says.
    pub fn sums(&self, package: Package) -> Option<String> {
        let listed = self
            .assets
            .iter()
            .any(|a| a.name.eq_ignore_ascii_case(SUMS));
        let folder = package.asset.url.strip_suffix(&package.asset.name)?;
        listed.then(|| format!("{folder}{SUMS}"))
    }

    /// The release's own page.
    pub fn page(&self) -> String {
        format!("{GITHUB}releases/tag/{}", self.tag_name)
    }

    /// The day it was published, where the player is.
    pub fn day(&self) -> Option<String> {
        let time = DateTime::parse_from_rfc3339(&self.published_at).ok()?;
        Some(time.with_timezone(&Local).format("%Y-%m-%d").to_string())
    }
}

/// The SHA-256 a `SHA256SUMS.txt` has for a file.
pub fn sum_of(sums: &str, name: &str) -> Option<String> {
    let sum = |line: &str| {
        let (hash, file) = line.trim_end().split_at_checked(64)?;
        let file = file.strip_prefix(char::is_whitespace)?.trim_start();
        let file = file.strip_prefix('*').unwrap_or(file);
        let is_hash = hash.bytes().all(|b| b.is_ascii_hexdigit());
        (is_hash && file.eq_ignore_ascii_case(name)).then(|| hash.to_owned())
    };
    // The last one, as in the PowerShell launcher.
    sums.lines().filter_map(sum).next_back()
}

/// A release the player can switch to.
#[derive(Clone, Debug)]
pub struct Listed {
    pub build: Version,
    pub number: String,
    pub day: String,
    pub size: u64,
    pub release: Release,
}

/// `Get-LauncherReleases`, the newest first.
pub fn listed(releases: Vec<Release>) -> Vec<Listed> {
    let mut list: Vec<Listed> = vec![];
    for release in releases {
        let Some(package) = release.package(true) else {
            continue;
        };
        let (number, size) = (package.number.to_owned(), package.asset.size);
        let Some(build) = Version::parse(&number) else {
            continue;
        };
        if list.iter().all(|known| known.number != number) {
            let day = release.day().unwrap_or_default();
            list.push(Listed {
                build,
                number,
                day,
                size,
                release,
            });
        }
    }
    list.sort_by(|a, b| b.build.cmp(&a.build));
    list
}

/// Who is asked. Tests have their own.
pub struct Servers {
    api: String,
    github: String,
    backup: String,
    /// For one answer, to its last byte. Three of them are asked for the newest release at most, so that ends within the
    /// 32 seconds the PowerShell launcher gives it.
    limit: Duration,
}

impl Default for Servers {
    fn default() -> Self {
        Self {
            api: format!("https://api.github.com/repos/{PROJECT}/"),
            github: GITHUB.to_owned(),
            backup: "https://git.gtahub.st/api/v1/repos/MrEikka/jaxe/".to_owned(),
            limit: Duration::from_secs(10),
        }
    }
}

/// `limit` is for the whole answer: a server that sends a byte now and then does not keep the player waiting.
fn request(url: &str, limit: Duration) -> io::Result<RequestBuilder<WithoutBody>> {
    let request = net::agent(url, limit.as_secs().max(1))?.get(url);
    Ok(request.config().timeout_global(Some(limit)).build())
}

pub fn get_text(url: &str, limit: Duration) -> io::Result<String> {
    let failed = |error| match error {
        ureq::Error::Timeout(_) => io::Error::from(io::ErrorKind::TimedOut),
        error => io::Error::other(error),
    };
    let mut answer = request(url, limit)?.call().map_err(failed)?;
    let body = answer.body_mut().with_config().limit(LARGEST_ANSWER);
    body.read_to_string().map_err(failed)
}

/// Why a server did not answer.
pub fn why(error: &io::Error) -> Arg {
    match error.kind() {
        io::ErrorKind::TimedOut => text!("release.timeout").into(),
        _ => error.into(),
    }
}

/// One page of GitHub's list, and whether another follows.
pub struct Page {
    pub releases: Vec<Release>,
    pub more: bool,
}

impl Servers {
    #[cfg(test)]
    pub fn at(address: &str) -> Self {
        Self {
            api: format!("{address}api/"),
            github: format!("{address}github/"),
            backup: format!("{address}backup/"),
            limit: Duration::from_secs(1),
        }
    }

    /// `Get-LauncherReleasePage`, counted from 1.
    pub fn page(&self, page: u32) -> io::Result<Page> {
        let url = format!("{}releases?per_page={PER_PAGE}&page={page}", self.api);
        let answer: Vec<Value> = serde_json::from_str(&get_text(&url, self.limit * 2)?)?;
        let more = answer.len() == PER_PAGE;
        // One that cannot be read does not hide the others.
        let releases = answer.into_iter().map(serde_json::from_value);
        Ok(Page {
            releases: releases.filter_map(Result::ok).collect(),
            more,
        })
    }

    /// The newest release, as `Check-Update` asks for it.
    pub fn latest(&self) -> io::Result<Release> {
        let ask = |server: &str| {
            let answer = get_text(&format!("{server}releases/latest"), self.limit)?;
            Ok(serde_json::from_str(&answer)?)
        };
        if let Ok(release) = ask(&self.api) {
            return Ok(release);
        }
        // The API allows 60 requests an hour per address. The release page has no such limit, and its redirect names
        // the newest tag. That download is checked against the release's SHA256SUMS.txt.
        if let Some(release) = self.latest_tag().as_deref().and_then(from_tag) {
            return Ok(release);
        }
        ask(&self.backup)
    }

    fn latest_tag(&self) -> Option<String> {
        let request = request(&format!("{}releases/latest", self.github), self.limit).ok()?;
        let answer = request.config().max_redirects(0).build().call().ok()?;
        let to = answer.headers().get("location")?.to_str().ok()?;
        to.rsplit('/').next().map(str::to_owned)
    }
}

/// A release of which only the tag is known, with the files every release has.
fn from_tag(tag: &str) -> Option<Release> {
    let number = number_of(tag)?;
    let asset = |name: String| Asset {
        url: format!("{GITHUB}releases/download/{tag}/{name}"),
        name,
        ..Asset::default()
    };
    Some(Release {
        tag_name: tag.to_owned(),
        assets: vec![asset(format!("jaxe-v{number}.zip")), asset(SUMS.to_owned())],
        ..Release::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn a_checksum_is_the_one_for_the_file() {
        let (one, two) = ("a".repeat(64), "B".repeat(64));
        let sums = format!(
            "\u{feff}junk\n{one}  jaxe-v1.0.zip.sig\r\n{one}\n{one} \n{one}x jaxe-v1.0.zip\nü\n{two} *JAXE-v1.0.zip \r\n"
        );
        assert_eq!(sum_of(&sums, "jaxe-v1.0.zip"), Some(two));
        assert_eq!(sum_of(&sums, "jaxe-v1.1.zip"), None);
        assert_eq!(sum_of("", "x"), None);
    }

    #[test]
    fn the_list_of_checksums_is_asked_for_beside_the_package_only() {
        let release: Release = serde_json::from_value(json!({ "tag_name": "v1.0", "assets": [
            { "name": "jaxe-v1.0.zip", "browser_download_url": format!("{BACKUP}releases/download/v1.0/jaxe-v1.0.zip") },
            { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/SHA256SUMS.txt" },
        ] }))
        .unwrap();
        let sums = release.sums(release.package(false).unwrap());
        assert_eq!(
            sums.unwrap(),
            format!("{BACKUP}releases/download/v1.0/SHA256SUMS.txt")
        );
    }

    /// Answers by the start of the path: a status, one header and a body.
    fn servers(answers: Vec<(&'static str, &'static str, String, String)>) -> Servers {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let known = answers.iter().find(|answer| path.starts_with(answer.0));
                let (status, header, body) =
                    known.map_or(("404 No", "X: x", ""), |a| (a.1, &*a.2, &*a.3));
                let length = body.len();
                let answer = format!(
                    "HTTP/1.1 {status}\r\n{header}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        Servers::at(&address)
    }

    #[test]
    fn the_newest_release_comes_from_the_first_server_that_knows_it() {
        let ok = |path, tag: &str| {
            (
                path,
                "200 OK",
                "X: x".to_owned(),
                json!({ "tag_name": tag }).to_string(),
            )
        };
        let api = || ok("/api/releases/latest", "v3.0");
        let backup = || ok("/backup/releases/latest", "v1.0");
        let to = |tag: &str| {
            let header = format!("Location: {GITHUB}releases/tag/{tag}");
            (
                "/github/releases/latest",
                "302 Found",
                header,
                String::new(),
            )
        };
        let tag = |answers| {
            servers(answers)
                .latest()
                .map(|release| release.tag_name)
                .ok()
        };
        assert_eq!(
            tag(vec![api(), to("v2.0"), backup()]).as_deref(),
            Some("v3.0")
        );
        assert_eq!(tag(vec![to("v2.0"), backup()]).as_deref(), Some("v2.0"));
        // The newest one is no launcher.
        assert_eq!(
            tag(vec![to("engine-v2.0"), backup()]).as_deref(),
            Some("v1.0")
        );
        assert_eq!(
            tag(vec![to("v2.0/../x?y"), backup()]).as_deref(),
            Some("v1.0")
        );
        assert_eq!(tag(vec![backup()]).as_deref(), Some("v1.0"));
        assert_eq!(tag(vec![]), None);

        let release = servers(vec![to("v2.0")]).latest().unwrap();
        let package = release.package(false).unwrap();
        assert_eq!(
            package.asset.url,
            format!("{GITHUB}releases/download/v2.0/jaxe-v2.0.zip")
        );
        assert!(package.asset.sha().is_none() && release.sums(package).is_some());
    }

    #[test]
    fn servers_that_never_finish_an_answer_do_not_keep_the_player_waiting() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n");
                    for _ in 0..200 {
                        std::thread::sleep(Duration::from_millis(50));
                        let _ = stream.write_all(b" ");
                    }
                });
            }
        });
        let servers = Servers {
            limit: Duration::from_millis(300),
            ..Servers::at(&address)
        };
        let start = std::time::Instant::now();
        let error = servers.latest().map(drop).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(why(&error), text!("release.timeout").into());
        assert!(Servers::default().limit * 3 <= Duration::from_secs(32));
    }

    #[test]
    fn a_page_says_whether_another_follows_and_skips_what_it_cannot_read() {
        let page = |rows: Vec<Value>| {
            let body = Value::from(rows).to_string();
            let path = "/api/releases?per_page=100&page=2";
            servers(vec![(path, "200 OK", "X: x".to_owned(), body)]).page(2)
        };
        let mut rows = vec![json!({ "tag_name": "v1.0" }); 98];
        rows.extend([json!(7), json!({ "tag_name": ["v1.0"] })]);
        let full = page(rows.clone()).unwrap();
        assert_eq!((full.releases.len(), full.more), (98, true));
        rows.pop();
        assert!(!page(rows).unwrap().more);
        assert!(servers(vec![]).page(1).is_err());
        let limit = json!({ "message": "API rate limit exceeded" }).to_string();
        let limited = servers(vec![("/api/", "200 OK", "X: x".to_owned(), limit)]);
        assert!(limited.page(1).is_err());
    }
}
