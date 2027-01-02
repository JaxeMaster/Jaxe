//! Installing a release: `Install-Update`.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, NaiveDate, TimeZone};

use super::ready::{self, Ready};
use super::releases::{Package, Release, get_text, sum_of};
use super::swap::{self, Lock, reason};
use crate::ctx::Ctx;
use crate::files::{self, TempDir};
use crate::net;
use crate::process;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Stop, Ui};

/// How long the new launcher may take to show its window.
const WINDOW_SHOWS: Duration = Duration::from_secs(45);
/// Far more than a release has, about 100 MB, and far more than it unpacks to.
const LARGEST_ZIP: u64 = 1 << 30;
const LARGEST: u64 = 4 << 30;

/// `Assert-LauncherIdle`.
fn check_idle(root: &Path) -> Done {
    if root.join("bin").join("jaxe.exe.new").exists() {
        return Err(text!("updates.enginePending").into());
    }
    if !process::none_runs(&process::ALL_ENGINES) {
        return Err(text!("updates.closeGame").into());
    }
    Ok(())
}

/// Downloads the release, puts it in the place of the install and starts the launcher again. This one closes then.
pub fn install(ctx: &Arc<Ctx>, ui: &dyn Ui, release: &Release) -> Done {
    let package = release.package(false).ok_or(text!("release.noMatch"))?;
    let root = &ctx.install.root;
    let result = (|| {
        check_idle(root)?;
        let temp = TempDir::new("update")?;
        let zip = temp.path().join(&package.asset.name);
        download(ui, release, package, &zip)?;
        let program = std::env::current_exe()?;
        put(
            root,
            &zip,
            package.number,
            ui,
            &|| check_idle(root),
            &|| start_again(ui, &program, root, WINDOW_SHOWS),
        )
    })();
    result.map_err(|stop| failed(text!("updates.failed"), stop))?;
    ctx.window.exit();
    Ok(())
}

/// Says first what did not work, then why.
fn failed(what: Text, stop: Stop) -> Stop {
    match stop {
        Stop::Failed(mut lines) => {
            let why = (!lines.is_empty()).then(|| reason(lines.remove(0)));
            let mut told = vec![match why {
                Some(why) => text!("updates.because", what, why),
                None => what,
            }];
            told.append(&mut lines);
            Stop::Failed(told)
        }
        Stop::Cancelled => Stop::Cancelled,
    }
}

fn download(ui: &dyn Ui, release: &Release, package: Package, to: &Path) -> Done {
    let asset = package.asset;
    // GitHub gives each file a digest; the backup server does not, and a release known by its tag alone has none
    // either. There the release's own list of checksums has the package.
    let sha = match (asset.sha(), release.sums(package)) {
        (Some(sha), _) => sha.to_owned(),
        // Another kind of checksum than the launcher knows.
        (None, _) if !asset.digest.is_empty() => return Err(text!("release.verifyFailed").into()),
        (None, Some(url)) => {
            let sums = get_text(&url, Duration::from_secs(30))
                .map_err(|e| failed(text!("release.verifyFailed"), e.into()))?;
            sum_of(&sums, &asset.name).ok_or(text!("updates.noChecksum"))?
        }
        (None, None) => return Err(text!("updates.noChecksum").into()),
    };
    let most = match asset.size {
        // Not told.
        0 => LARGEST_ZIP,
        size => size.min(LARGEST_ZIP),
    };
    net::download_sized(ui, &asset.name, &asset.url, &sha, most, to, 600)
        .map_err(|stop| failed(text!("release.downloadFailed"), stop))
}

/// Unpacks the package beside the install's files and exchanges them. `restart` still belongs to the exchange: when it
/// fails, the previous version is put back.
fn put(
    root: &Path,
    zip: &Path,
    build: &str,
    ui: &dyn Ui,
    idle: &dyn Fn() -> Done,
    restart: &dyn Fn() -> Done,
) -> Done {
    ui.step(text!("updates.unpacking"), None);
    let _lock = Lock::take(root).map_err(|_| text!("updates.locked"))?;
    let to = swap::prepare(root)?;
    let result = (|| {
        unpack(root, zip, &to).map_err(|e| failed(text!("release.extractFailed"), e.into()))?;
        swap::check_staging(root)?;
        let source = source_in(&to)?;
        // The game can have been started during the download.
        idle()?;
        ui.check()?;
        ui.step(text!("updates.replacing"), None);
        swap::replace(root, &source, build, &|| ui.check(), restart)
    })();
    if result.is_err() {
        swap::discard(root);
    }
    result
}

/// Unpacks with the times the files have in the zip, as .NET does: some are compared later by their age.
fn unpack(root: &Path, zip: &Path, to: &Path) -> io::Result<()> {
    files::unzip_fresh(zip, to, LARGEST, |file| swap::hold_entry(root, file, true))?;
    let mut archive = zip::ZipArchive::new(File::open(zip)?).map_err(io::Error::other)?;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(io::Error::other)?;
        let Some(path) = files::entry_path(entry.name()).filter(|_| entry.is_file()) else {
            continue;
        };
        let path = to.join(path);
        let _parents = swap::hold_entry(root, &path, false)?;
        let file = File::options().write(true).open(&path)?;
        if let Some(time) = entry.last_modified().and_then(local_time) {
            // A wrong age is no reason to give up the update.
            let _ = file.set_modified(time);
        }
        // On the drive before the old files go.
        file.sync_all()?;
    }
    Ok(())
}

/// A zip has the time of the clock on the wall.
fn local_time(time: zip::DateTime) -> Option<SystemTime> {
    let day = (time.year().into(), time.month().into(), time.day().into());
    let day = NaiveDate::from_ymd_opt(day.0, day.1, day.2)?;
    let time = (
        time.hour().into(),
        time.minute().into(),
        time.second().into(),
    );
    let time = day.and_hms_opt(time.0, time.1, time.2)?;
    Some(Local.from_local_datetime(&time).earliest()?.into())
}

/// The folder in the package that has the launcher; some have everything one folder deeper.
fn source_in(dir: &Path) -> Done<PathBuf> {
    fn find(dir: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                find(&entry.path(), found)?;
            } else if entry.file_name().eq_ignore_ascii_case("jaxe.ps1") {
                found.push(dir.to_owned());
            }
        }
        Ok(())
    }
    let mut found = vec![];
    find(dir, &mut found)?;
    match <[PathBuf; 1]>::try_from(found) {
        Ok([one]) => Ok(one),
        Err(_) => Err(text!("updates.oneLauncher").into()),
    }
}

/// Starts this launcher's program again and waits for its window.
fn start_again(ui: &dyn Ui, program: &Path, root: &Path, limit: Duration) -> Done {
    ui.step(text!("updates.restarting"), None);
    let ready = Ready::new()?;
    let mut child = Command::new(program)
        .current_dir(root)
        .env(ready::VARIABLE, &ready.name)
        .spawn()?;
    let start = Instant::now();
    let why: Stop = loop {
        if ready.wait(Duration::from_millis(100)) {
            return Ok(());
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return Err(text!("updates.exited").into());
        }
        if ui.cancelled() {
            break Stop::Cancelled;
        }
        if start.elapsed() >= limit {
            break text!("updates.noWindow").into();
        }
    };
    // Its files are about to be taken back.
    let _ = child.kill().and_then(|()| child.wait());
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Script;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;

    const LAUNCHER: [&str; 3] = ["jaxe.ps1", "jaxe Launcher.cmd", "bin/jaxe.exe"];

    #[test]
    fn release_extraction_is_confined_to_fresh_staging_files() {
        let test = testing::ctx("stage-files");
        let root = &test.install.root;
        let zip = zip_of(&test, "", &["nested/item.txt"]);
        let stage = swap::prepare(root).unwrap();
        let outside = root.join("other");
        assert!(unpack(root, &zip, &outside).is_err());
        assert!(!outside.exists());
        assert!(swap::hold_entry(root, &stage, false).is_err());
        assert!(swap::hold_entry(root, &stage.join("../other"), true).is_err());
        unpack(root, &zip, &stage).unwrap();
        let file = stage.join("nested/item.txt");
        fs::write(&file, b"local edit").unwrap();
        assert_eq!(
            unpack(root, &zip, &stage).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&file).unwrap(), b"local edit");
    }

    #[test]
    fn old_releases_need_the_cmd_and_never_reinstall_the_starter_exe() {
        let test = testing::ctx("starter");
        let ui = Script::default();
        let names = ["jaxe.ps1", "bin/jaxe.exe", "jaxe Launcher.exe"];
        let zip = zip_of(&test, "", &names);
        let err = put_it(&test, &zip, &ui, &|| Ok(())).unwrap_err();
        assert_eq!(err, "The package is missing jaxe Launcher.cmd.");
        let zip = zip_of(&test, "", &[&names[..], &["jaxe Launcher.cmd"]].concat());
        put_it(&test, &zip, &ui, &|| Ok(())).unwrap();
        assert!(!test.install.root.join("jaxe Launcher.exe").exists());
        assert!(test.install.root.join("jaxe Launcher.cmd").is_file());
    }

    #[test]
    fn old_releases_cannot_reinstall_retired_radio_files() {
        let test = testing::ctx("retired-update");
        let retired = [
            "preinstalled/ADDSPOTIFY.zip",
            "preinstalled/SpotifyRadioBridgeCLI-v1.9.4.zip",
            "bin/mods/zSpotifyRadioTrial.dll",
            "bin/mods/SpotifySpatialAudio.exe",
            "bin/mods/SpotifyRadioMetadata.exe",
            "bin/mods/RadioControlPanel.exe",
        ];
        let prone = "preinstalled/AddProne.zip";
        let saved = "addons/AddSpotify/version.txt";
        let cache = test.file(&format!("jaxe/{saved}"), "old");
        let names = [&LAUNCHER[..], &retired, &[prone, saved]].concat();
        let zip = zip_of(&test, "jaxe/", &names);
        put_it(&test, &zip, &Script::default(), &|| Ok(())).unwrap();
        let root = &test.install.root;
        assert!(root.join(prone).is_file());
        assert_eq!(fs::read_to_string(cache).unwrap(), "old");
        for name in retired {
            assert!(!root.join(name).exists(), "{name}");
        }
    }

    /// Each file has its own name as its content.
    fn zip_of(test: &Test, folder: &str, names: &[&str]) -> PathBuf {
        let zip = test.file("x.zip", "");
        let mut writer = zip::ZipWriter::new(File::create(&zip).unwrap());
        let time = zip::DateTime::from_date_and_time(2026, 7, 1, 12, 30, 0).unwrap();
        let options = zip::write::SimpleFileOptions::default().last_modified_time(time);
        for name in names {
            writer
                .start_file(format!("{folder}{name}"), options)
                .unwrap();
            writer.write_all(name.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        zip
    }

    fn put_it(test: &Test, zip: &Path, ui: &Script, idle: &dyn Fn() -> Done) -> Result<(), String> {
        let root = &test.ctx.install.root;
        put(root, zip, "2.0.0", ui, idle, &|| Ok(())).map_err(told)
    }

    fn told(stop: Stop) -> String {
        match stop {
            Stop::Cancelled => "cancelled".to_owned(),
            Stop::Failed(lines) => lines
                .iter()
                .map(Text::english)
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    #[test]
    fn a_release_is_unpacked_with_its_times_and_put_in_place() {
        for folder in ["", "jaxe-v2.0.0/"] {
            let test = testing::ctx("install-ok");
            let zip = zip_of(&test, folder, &LAUNCHER);
            put_it(&test, &zip, &Script::default(), &|| Ok(())).unwrap();
            let root = &test.ctx.install.root;
            assert_eq!(fs::read(root.join("jaxe.ps1")).unwrap(), b"jaxe.ps1");
            assert_eq!(test.ctx.install.version(), "2.0.0");
            let time = fs::metadata(root.join("bin/jaxe.exe")).unwrap();
            let time = chrono::DateTime::<Local>::from(time.modified().unwrap());
            assert_eq!(time.format("%F %T").to_string(), "2026-07-01 12:30:00");
            assert!(!swap::is_unsettled(root));
        }
    }

    #[test]
    fn what_ends_an_update_before_the_exchange_changes_nothing() {
        let test = testing::ctx("install-early");
        let root = &test.ctx.install.root;
        let unchanged = || {
            assert_eq!(fs::read(root.join("jaxe.ps1")).unwrap(), b"");
            assert!(!root.join("version.txt").exists());
            assert!(!swap::is_unsettled(root));
        };
        let ui = Script::default();
        let zip = zip_of(&test, "", &LAUNCHER);

        // The game was started during the download.
        let closed = || Err(text!("updates.closeGame").into());
        assert_eq!(
            put_it(&test, &zip, &ui, &closed).unwrap_err(),
            "Close the game first, then switch versions."
        );
        unchanged();

        let lock = Lock::take(root).unwrap();
        let error = put_it(&test, &zip, &ui, &|| Ok(())).unwrap_err();
        assert!(error.starts_with("Another jaxe launcher"), "{error}");
        drop(lock);
        unchanged();

        ui.stop.store(true, Ordering::Relaxed);
        assert_eq!(
            put_it(&test, &zip, &ui, &|| Ok(())).unwrap_err(),
            "cancelled"
        );
        ui.stop.store(false, Ordering::Relaxed);
        unchanged();

        let half = fs::read(&zip).unwrap();
        fs::write(&zip, &half[..half.len() / 2]).unwrap();
        let error = put_it(&test, &zip, &ui, &|| Ok(())).unwrap_err();
        assert!(error.starts_with("Package extraction failed. "), "{error}");
        unchanged();

        let two = [&LAUNCHER[..], &["old/JAXE.ps1"]].concat();
        for names in [&two[..], &["readme.txt"]] {
            let zip = zip_of(&test, "", names);
            let error = put_it(&test, &zip, &ui, &|| Ok(())).unwrap_err();
            assert_eq!(error, "Expected one launcher in the release ZIP.");
            unchanged();
        }
    }

    #[test]
    fn a_new_launcher_that_gives_up_after_its_start_has_not_cleared_the_old_files_away() {
        let test = testing::ctx("install-early-settle");
        let root = &test.ctx.install.root;
        test.file("jaxe/version.txt", "1.0.0");
        test.file("jaxe/bin/jaxe.exe", "old");
        let zip = zip_of(&test, "", &LAUNCHER);
        let restart = || {
            let ready = Ready::new()?;
            let pause = Duration::from_millis(20);
            super::super::start(&test.ctx, Some(ready.name.clone()), pause);
            std::thread::sleep(pause * 5);
            Err(text!("updates.exited").into())
        };
        let ui = Script::default();
        let result = put(root, &zip, "2.0.0", &ui, &|| Ok(()), &restart).map_err(told);
        assert_eq!(
            result.unwrap_err(),
            "The previous version was restored. [launcher restart] The updated launcher exited during startup."
        );
        assert_eq!(test.ctx.install.version(), "1.0.0");
        assert_eq!(fs::read(root.join("bin/jaxe.exe")).unwrap(), b"old");
        assert!(!swap::is_unsettled(root));
    }

    /// Answers each request with what `answers` has for its path.
    fn server(answers: Vec<(&'static str, &'static str)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let body = answers.iter().find(|(name, _)| path.ends_with(name));
                let (state, body) =
                    body.map_or(("404 Not Found", ""), |(_, body)| ("200 OK", body));
                let head = format!("HTTP/1.1 {state}\r\nContent-Length: {}\r\n", body.len());
                let _ =
                    stream.write_all(format!("{head}Connection: close\r\n\r\n{body}").as_bytes());
            }
        });
        address
    }

    #[test]
    fn a_download_is_checked_against_the_digest_or_the_releases_list_and_never_unchecked() {
        const SHA: &str = "27042f4e6eca7d0b2a7ee4026df2ecfa51d3339e6d122aa099118ecd8563bad9";
        const SUMS: &str =
            "27042f4e6eca7d0b2a7ee4026df2ecfa51d3339e6d122aa099118ecd8563bad9  jaxe-v2.0.0.zip\n";
        let test = testing::ctx("install-download");
        let to = test.dir().join("jaxe-v2.0.0.zip");
        let get = |body: &'static str, size: u64, digest: &str, sums: Option<&'static str>| {
            let mut answers = vec![("jaxe-v2.0.0.zip", body)];
            answers.extend(sums.map(|sums| ("SHA256SUMS.txt", sums)));
            let mut assets = vec![serde_json::json!({
                "name": "jaxe-v2.0.0.zip",
                "browser_download_url": format!("{}jaxe-v2.0.0.zip", server(answers)),
                "size": size,
                "digest": digest,
            })];
            assets.extend(sums.map(|_| serde_json::json!({ "name": "SHA256SUMS.txt" })));
            let release = serde_json::json!({ "tag_name": "v2.0.0", "assets": assets });
            let release: Release = serde_json::from_value(release).unwrap();
            let package = Package {
                number: "2.0.0",
                asset: &release.assets[0],
            };
            let _ = fs::remove_file(&to);
            let result = download(&Script::default(), &release, package, &to).map_err(told);
            assert_eq!(to.exists(), result.is_ok());
            result
        };
        let digest = format!("sha256:{SHA}");
        get("right", 5, &digest, None).unwrap();
        get("right", 5, "", Some(SUMS)).unwrap();
        let wrong =
            "Package download failed. jaxe-v2.0.0.zip was downloaded but is not the expected file.";
        assert_eq!(get("wrong", 5, &digest, Some(SUMS)).unwrap_err(), wrong);
        assert_eq!(get("wrong", 5, "", Some(SUMS)).unwrap_err(), wrong);
        // The server sends more than GitHub said.
        assert_eq!(get("right", 4, &digest, None).unwrap_err(), wrong);
        get("right", 0, &digest, None).unwrap();
        let none = "The download has no SHA-256 checksum to verify it against; get the update from the release page.";
        assert_eq!(get("right", 5, "", None).unwrap_err(), none);
        assert_eq!(
            get("right", 5, "", Some("0000  other.zip")).unwrap_err(),
            none
        );
        assert_eq!(
            get("right", 5, "md5:00", Some(SUMS)).unwrap_err(),
            "Package verification failed."
        );
    }

    /// Notes its process number and does this.
    #[cfg(windows)]
    fn launcher(does: &str) -> String {
        format!(
            r#"using System;
            using System.Threading;
            class Program {{
                static void Main() {{
                    System.IO.File.WriteAllText("pid", "" + System.Diagnostics.Process.GetCurrentProcess().Id);
                    {does}
                }}
            }}"#
        )
    }

    #[test]
    fn the_new_launcher_must_show_its_window_and_is_ended_when_it_does_not() {
        let test = testing::ctx("install-restart");
        let root = &test.ctx.install.root;
        let ui = Script::default();
        #[cfg(unix)]
        let (answers, exits, sleeps) = (
            r#"printf ready > "${TMPDIR:-/tmp}/$(printf %s "$JAXE_LAUNCHER_READY" | tr '\\' '-')"; sleep 3"#,
            "exit 0",
            "exec sleep 60",
        );
        #[cfg(windows)]
        let (answers, exits, sleeps) = (
            r#"EventWaitHandle.OpenExisting(Environment.GetEnvironmentVariable("JAXE_LAUNCHER_READY")).Set();
                Thread.Sleep(3000);"#,
            "",
            "Thread.Sleep(60000);",
        );
        let mut number = 0;
        let mut start = |script: &str, limit| {
            number += 1;
            let program = test.dir().join(format!("launcher{number}.exe"));
            #[cfg(unix)]
            testing::program(&program, &format!("echo $$ > pid\n{script}"));
            #[cfg(windows)]
            fs::write(&program, testing::compiled(&launcher(script))).unwrap();
            start_again(&ui, &program, root, Duration::from_millis(limit)).map_err(told)
        };
        start(answers, 20_000).unwrap();
        assert_eq!(
            start(exits, 20_000).unwrap_err(),
            "The updated launcher exited during startup."
        );
        let gone = || {
            let pid = fs::read_to_string(root.join("pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            process::wait_gone(&[pid], Duration::from_secs(5))
        };
        assert_eq!(
            start(sleeps, 700).unwrap_err(),
            "The updated launcher did not display its window."
        );
        assert!(gone());
        ui.stop.store(true, Ordering::Relaxed);
        assert_eq!(start(sleeps, 20_000).unwrap_err(), "cancelled");
        assert!(gone());
    }
}
