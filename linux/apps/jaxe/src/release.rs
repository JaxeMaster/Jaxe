//! This build's version, the Linux releases on GitHub with their notes, and putting a newer one in this one's place.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

const RELEASES: &str = "https://api.github.com/repos/JaxeMaster/Jaxe/releases?per_page=100";
const PAGE: &str = "https://github.com/JaxeMaster/Jaxe/releases";
/// Linux releases have tags of their own: the Windows launcher takes any other version tag for its own build.
const TAG: &str = "linux-v";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// The day it came out, as 2026-12-21.
    pub date: String,
    pub notes: String,
}

/// A text file the release holds beside the program.
fn beside(name: &str) -> Option<String> {
    let text = std::fs::read_to_string(std::env::current_exe().ok()?.with_file_name(name)).ok()?;
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

/// The version of the release this program came in; None for a build of the source.
pub fn version() -> Option<String> {
    beside("version.txt").filter(|version| number(version).is_some())
}

/// What this build is called in the game: the release's version, or the commit of a build of the source.
pub fn name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| version().unwrap_or_else(|| crate::revision::SHORT.to_owned()))
}

/// The notes in the release, which show without internet too.
pub fn notes() -> Option<String> {
    beside("RELEASE.md")
}

fn number(version: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = version.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|parts| (2..=4).contains(&parts.len()))
}

/// The newest release, when it is newer than `installed`.
pub fn newer<'a>(releases: &'a [Release], installed: &str) -> Option<&'a Release> {
    releases.first().filter(|newest| number(&newest.version) > number(installed))
}

/// The page to download `version` from, or the list of the Linux releases.
pub fn page(version: &str) -> String {
    match number(version) {
        Some(_) => format!("{PAGE}/tag/{TAG}{version}"),
        None => format!("{PAGE}?q={TAG}"),
    }
}

/// The published Linux releases, newest first.
pub fn published() -> Result<Vec<Release>, String> {
    every(|page| curl(&["--max-time", "20", "--max-filesize", "8000000", &format!("{RELEASES}&page={page}")]))
}

/// Goes through the pages of the release list: the Windows releases on it can fill the first ones.
fn every(mut get: impl FnMut(usize) -> Result<Vec<u8>, String>) -> Result<Vec<Release>, String> {
    let mut releases = Vec::new();
    // shortcut: 1,000 releases are read, raise it before the list grows past that.
    for page in 1..=10 {
        let (found, listed) = read(&get(page)?)?;
        releases.extend(found);
        if listed < 100 {
            break;
        }
    }
    releases.sort_by_key(|release| std::cmp::Reverse(number(&release.version)));
    Ok(releases)
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(["-q", "-fsSL", "--proto", "=https", "--connect-timeout", "10", "-A", "jaxe-launcher"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("curl: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(said.lines().next_back().unwrap_or("no answer from GitHub").to_owned());
    }
    Ok(output.stdout)
}

/// Puts release `version` in the place of the one this program came in, and names the program to start.
pub fn install(version: &str) -> Result<PathBuf, String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let home = program.parent().ok_or("this program has no folder")?;
    if number(version).is_none() {
        return Err(format!("{version} is not a version"));
    }
    let work = tempfile::Builder::new()
        .prefix(".update-")
        .tempdir_in(home)
        .map_err(|error| format!("{} can't be written: {error}", home.display()))?;
    let (name, from) = (archive(version), format!("{PAGE}/download/{TAG}{version}"));
    let download = work.path().join(&name);
    let sums = curl(&["--max-time", "20", "--max-filesize", "100000", &format!("{from}/SHA256SUMS.txt")])?;
    let wanted = checksum(&String::from_utf8_lossy(&sums), &name).ok_or("the release has no checksum for its Linux download")?;
    let path = download.to_string_lossy();
    curl(&["--retry", "3", "--speed-limit", "1000", "--speed-time", "60", "--max-filesize", "1000000000", "-o", &path, &format!("{from}/{name}")])?;
    if crate::setup::tool::sha256_of(&download).map_err(|error| error.to_string())? != wanted {
        return Err("the download is damaged: its checksum is wrong".to_owned());
    }
    let unpacked = work.path().join("new");
    unpack(&download, &unpacked)?;
    let new = unpacked.join("jaxe");
    fits(&new, version)?;
    place(&new, home).map_err(|error| format!("{}: {error}", home.display()))?;
    Ok(program)
}

/// The file scripts/package.sh writes for `version`.
fn archive(version: &str) -> String {
    format!("jaxe-{TAG}{version}.tar.xz")
}

/// Unpacks a release into the new folder `into`.
fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    std::fs::create_dir(into).map_err(|error| format!("{}: {error}", into.display()))?;
    let tar = Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(into).stdin(Stdio::null()).output();
    let tar = tar.map_err(|error| format!("tar: {error}"))?;
    if !tar.status.success() {
        return Err(format!("tar: {}", String::from_utf8_lossy(&tar.stderr).trim()));
    }
    Ok(())
}

/// The SHA-256 a `sha256sum` list has for `name`.
fn checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let fits = file.trim_start().trim_start_matches('*') == name && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
        fits.then(|| sum.to_ascii_lowercase())
    })
}

/// Only the Linux build of `version` takes this one's place, whatever a download is called.
fn fits(new: &Path, version: &str) -> Result<(), String> {
    use std::io::Read;
    let named = std::fs::read_to_string(new.join("version.txt")).unwrap_or_default();
    let mut magic = [0; 4];
    let read = std::fs::File::open(new.join("jaxe")).and_then(|mut file| file.read_exact(&mut magic));
    if read.is_err() || &magic != b"\x7fELF" || named.trim() != version {
        return Err(format!("the download is not Jaxe {version} for Linux"));
    }
    Ok(())
}

/// Moves the files of `new` over those in `home`. What else is there stays, and so does a mouse tuning file, which is
/// there to be edited. The program goes in last but one and the version last, so a move that fails is offered again.
fn place(new: &Path, home: &Path) -> std::io::Result<()> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        std::fs::create_dir_all(home.join(&folder))?;
        for entry in std::fs::read_dir(new.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            if entry.file_type()?.is_dir() { folders.push(path) } else { files.push(path) }
        }
    }
    files.sort_by_key(|path| (path == Path::new("version.txt"), path == Path::new("jaxe")));
    for path in files {
        let to = home.join(&path);
        if path != Path::new("mouse-tune.txt") || !to.exists() {
            std::fs::rename(new.join(&path), to)?;
        }
    }
    Ok(())
}

/// The Linux releases on one page of the list, and how many of any kind it has.
fn read(json: &[u8]) -> Result<(Vec<Release>, usize), String> {
    #[derive(Deserialize)]
    struct Listed {
        tag_name: String,
        published_at: Option<String>,
        body: Option<String>,
        draft: bool,
        prerelease: bool,
    }
    let listed: Vec<Listed> = serde_json::from_slice(json).map_err(|error| format!("GitHub's answer: {error}"))?;
    let count = listed.len();
    let releases = listed
        .into_iter()
        .filter(|release| !release.draft && !release.prerelease)
        .filter_map(|release| {
            let version = release.tag_name.strip_prefix(TAG).filter(|version| number(version).is_some())?;
            Some(Release {
                version: version.to_owned(),
                date: release.published_at.unwrap_or_default().chars().take(10).collect(),
                notes: release.body.unwrap_or_default(),
            })
        })
        .collect();
    Ok((releases, count))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Heading,
    Bullet,
    Text,
}

/// Notes as plain lines, their markdown marks taken out: a line in bold alone is a heading, as in our release notes.
pub fn lines(notes: &str) -> Vec<(Kind, String)> {
    let line = |raw: &str| {
        let text = raw.trim();
        if text.chars().all(|mark| "-=_*".contains(mark)) {
            return None;
        }
        let bold = text.strip_prefix("**").and_then(|rest| rest.strip_suffix("**")).filter(|inner| !inner.contains("**"));
        let heading = bold.or_else(|| text.starts_with('#').then(|| text.trim_start_matches('#').trim_start()));
        let bullet = ["- ", "* ", "• "].iter().find_map(|mark| text.strip_prefix(mark));
        let (kind, text) = match (heading, bullet) {
            (Some(text), _) => (Kind::Heading, text),
            (None, Some(text)) => (Kind::Bullet, text),
            (None, None) => (Kind::Text, text),
        };
        Some((kind, text.replace("**", "").replace('`', "")))
    };
    notes.lines().filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, draft: bool, prerelease: bool) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag, "draft": draft, "prerelease": prerelease,
            "published_at": "2026-12-21T20:00:00Z", "body": "- One",
        })
    }

    #[test]
    fn a_linux_release_behind_a_full_page_of_windows_ones_is_found() {
        let windows: Vec<_> = (0..100).map(|n| release(&format!("v2027.1.{n}"), false, false)).collect();
        let pages = [windows, vec![release("jaxe-v2027.2.1", false, false), release("linux-v2026.12.21.1", false, false)]];
        let mut asked = Vec::new();
        let found = every(|page| {
            asked.push(page);
            Ok(serde_json::to_vec(&pages[page - 1]).unwrap())
        });
        let versions: Vec<String> = found.unwrap().into_iter().map(|release| release.version).collect();
        assert_eq!((asked, versions), (vec![1, 2], vec!["2026.12.21.1".to_owned()]));
        assert!(every(|_| Err("offline".to_owned())).is_err());
    }

    #[test]
    fn only_the_linux_build_of_the_version_asked_for_is_put_in_place() {
        let folder = tempfile::tempdir().unwrap();
        for (version, program, fits) in [
            ("2026.12.23.1", &b"\x7fELF program"[..], true),
            ("2026.12.23.1", b"MZ\x90\0 a Windows program", false),
            ("2026.12.24.1", b"\x7fELF program", false),
        ] {
            std::fs::write(folder.path().join("version.txt"), format!("{version}\n")).unwrap();
            std::fs::write(folder.path().join("jaxe"), program).unwrap();
            assert_eq!(super::fits(folder.path(), "2026.12.23.1").is_ok(), fits, "{version} {program:?}");
        }
        assert!(super::fits(&folder.path().join("jaxe.exe"), "2026.12.23.1").is_err(), "no such folder");
    }

    #[test]
    fn a_checksum_is_the_one_for_the_file_asked_for() {
        let sum = "ab".repeat(32);
        let (this, next) = (archive("1.0"), archive("1.1"));
        let sums = format!("{}  jaxe-v1.0.zip\n{sum}  {this}\n", "cd".repeat(32));
        assert_eq!(checksum(&sums, &this), Some(sum));
        assert_eq!(checksum(&sums, &next), None);
        assert_eq!(checksum(&format!("abcd  {this}"), &this), None, "too short for a SHA-256");
    }

    #[test]
    fn a_packed_release_unpacks_with_its_program_still_a_program() {
        use std::os::unix::fs::PermissionsExt;
        assert!(include_str!("../../../scripts/package.sh").contains(&archive("$version")), "one name on both sides");
        let folder = tempfile::tempdir().unwrap();
        let (stage, packed) = (folder.path().join("jaxe"), folder.path().join(archive("2026.12.23.1")));
        std::fs::create_dir(&stage).unwrap();
        std::fs::write(stage.join("version.txt"), "2026.12.23.1\n").unwrap();
        std::fs::write(stage.join("jaxe"), b"\x7fELF program").unwrap();
        std::fs::set_permissions(stage.join("jaxe"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let made = Command::new("tar").arg("-cJf").arg(&packed).arg("-C").arg(folder.path()).arg("jaxe").status();
        assert!(made.unwrap().success());

        let new = folder.path().join("new");
        unpack(&packed, &new).unwrap();
        assert_eq!(fits(&new.join("jaxe"), "2026.12.23.1"), Ok(()));
        let mode = std::fs::metadata(new.join("jaxe/jaxe")).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111, "{mode:o}");

        std::fs::write(&packed, "not an archive").unwrap();
        assert!(unpack(&packed, &folder.path().join("other")).is_err_and(|why| why.starts_with("tar: ")));
    }

    #[test]
    fn an_update_replaces_the_releases_files_and_leaves_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let (new, home) = (folder.path().join("new"), folder.path().join("home"));
        let write = |root: &Path, files: &[(&str, &str)]| {
            for (name, text) in files {
                std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
                std::fs::write(root.join(name), text).unwrap();
            }
        };
        write(&home, &[("jaxe", "old"), ("version.txt", "1"), ("mouse-tune.txt", "edited"), ("mine/notes.txt", "kept")]);
        write(&new, &[("jaxe", "new"), ("version.txt", "2"), ("mouse-tune.txt", "stock"), ("bench/save/0", "save")]);
        place(&new, &home).unwrap();
        let read = |name: &str| std::fs::read_to_string(home.join(name)).unwrap();
        let after = ["jaxe", "version.txt", "mouse-tune.txt", "mine/notes.txt", "bench/save/0"].map(read);
        assert_eq!(after, ["new", "2", "edited", "kept", "save"]);
    }

    #[test]
    fn only_published_linux_releases_are_offered_newest_first() {
        let json = serde_json::json!([
            release("v2026.12.30.1", false, false),
            release("linux-v2026.12.9.2", false, false),
            release("linux-v2026.12.21.1", false, false),
            release("linux-v2026.12.22.1", true, false),
            release("linux-v2026.12.23.1", false, true),
            release("linux-vnext", false, false),
        ]);
        let found = every(|_| Ok(json.to_string().into_bytes())).unwrap();
        let versions: Vec<&str> = found.iter().map(|release| release.version.as_str()).collect();
        assert_eq!(versions, ["2026.12.21.1", "2026.12.9.2"]);
        assert_eq!((found[0].date.as_str(), found[0].notes.as_str()), ("2026-12-21", "- One"));

        for (installed, offered) in [("2026.12.9.2", true), ("2026.12.21.1", false), ("2026.12.21.2", false), ("2027.1.1", false)] {
            assert_eq!(newer(&found, installed).is_some(), offered, "{installed}");
        }
        assert!(read(b"<html>").is_err());
    }

    #[test]
    fn a_page_link_holds_nothing_but_a_version() {
        assert_eq!(page("2026.12.21.1"), "https://github.com/JaxeMaster/Jaxe/releases/tag/linux-v2026.12.21.1");
        for none in ["", "1.2/../../evil"] {
            assert_eq!(page(none), "https://github.com/JaxeMaster/Jaxe/releases?q=linux-v");
        }
    }

    #[test]
    fn notes_read_as_plain_lines() {
        let notes = "# Title\n\n**Launcher**\n- Uses `curl` for **downloads**\n* Second\n---\nPlain **word** here\n";
        let want = [
            (Kind::Heading, "Title"),
            (Kind::Heading, "Launcher"),
            (Kind::Bullet, "Uses curl for downloads"),
            (Kind::Bullet, "Second"),
            (Kind::Text, "Plain word here"),
        ];
        assert_eq!(lines(notes), want.map(|(kind, text)| (kind, text.to_owned())));
    }
}
