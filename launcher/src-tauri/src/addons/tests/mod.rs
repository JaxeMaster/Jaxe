//! `parity` compares with the PowerShell launcher's own functions; `faults` and `delete` have what goes wrong half way,
//! and what this launcher does otherwise on purpose.

mod add;
mod delete;
mod faults;
mod manage;
mod parity;
mod plugins;
mod together;

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::base::{Base, Download, Web};
use super::pins::Pin;
use super::place::files_in;
use crate::files::{self, sha256, write_whole};
use crate::settings::Settings;
use crate::text;
use crate::ui::{Done, Ui};

type Files<'a> = &'a [(&'a str, &'a str)];

/// What an address answers. tools/addons-run.ps1 has the same list.
#[derive(Clone, Default, Serialize)]
struct Page {
    text: Option<String>,
    /// Where it sends to.
    to: Option<String>,
    /// A file in the folder of the pages.
    file: Option<String>,
    /// The hash of the real file this one stands for.
    claims: Option<String>,
}

#[derive(Clone, Default)]
pub struct Pages {
    dir: PathBuf,
    all: HashMap<String, Page>,
}

impl Web for Pages {
    fn text(&self, url: &str, _: u64) -> io::Result<String> {
        let page = self.all.get(url).and_then(|p| p.text.clone());
        page.ok_or_else(|| io::Error::other("offline"))
    }

    fn redirect(&self, url: &str, _: u64) -> io::Result<String> {
        let page = self.all.get(url).and_then(|p| p.to.clone());
        page.ok_or_else(|| io::Error::other("offline"))
    }

    fn file(&self, ui: &dyn Ui, file: Download, to: &Path, _: u64) -> Done {
        ui.check()?;
        let page = self.all.get(file.url);
        let page = page.ok_or_else(|| io::Error::other("offline"))?;
        let from = self.dir.join(page.file.as_deref().unwrap_or_default());
        let sha = page.claims.clone().map_or_else(|| sha256(&from), Ok)?;
        if !sha.eq_ignore_ascii_case(file.sha) {
            return Err(text!("app.wrongFile", file.name).into());
        }
        fs::copy(from, to)?;
        Ok(())
    }
}

impl Pages {
    /// Makes a zip in the folder of the pages and returns its hash.
    fn zip(&self, name: &str, files: Files) -> String {
        fs::create_dir_all(&self.dir).unwrap();
        let path = self.dir.join(name);
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, content) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        sha256(&path).unwrap()
    }

    fn says(&mut self, url: &str, text: impl Into<String>) {
        let text = Some(text.into());
        self.all.insert(
            url.to_owned(),
            Page {
                text,
                ..Page::default()
            },
        );
    }

    fn file(&mut self, url: &str, file: &str) {
        let file = Some(file.to_owned());
        self.all.insert(
            url.to_owned(),
            Page {
                file,
                ..Page::default()
            },
        );
    }

    /// A small file in the place of a pinned one.
    fn pinned(&mut self, pin: &Pin, file: &str) {
        self.file(&pin.url, file);
        self.all.get_mut(&pin.url).unwrap().claims = Some(pin.sha.clone());
    }

    fn sends(&mut self, url: &str, to: &str) {
        let to = Some(to.to_owned());
        self.all.insert(
            url.to_owned(),
            Page {
                to,
                ..Page::default()
            },
        );
    }

    /// A release in GitHub's API, with these files at their own addresses.
    fn release(&mut self, repo: &str, tag: &str, files: &[&str], sums: Option<&str>) -> String {
        let link = |file: &str| format!("https://github.com/{repo}/releases/download/{tag}/{file}");
        let mut assets = vec![];
        for file in files {
            let sha = sha256(&self.dir.join(file)).unwrap().to_lowercase();
            self.file(&link(file), file);
            assets.push(serde_json::json!({
                "name": file, "browser_download_url": link(file), "size": 5, "digest": format!("sha256:{sha}"),
            }));
        }
        if let Some(sums) = sums {
            self.says(&link("SHA256SUMS.txt"), sums);
            assets.push(serde_json::json!({
                "name": "SHA256SUMS.txt", "browser_download_url": link("SHA256SUMS.txt"),
            }));
        }
        serde_json::json!({ "tag_name": tag, "draft": false, "prerelease": false, "assets": assets })
            .to_string()
    }

    fn sums(&self, files: &[&str]) -> String {
        let line = |file: &&str| format!("{}  {file}\n", sha256(&self.dir.join(file)).unwrap());
        files.iter().map(line).collect()
    }
}

/// Writes files with one time for all, some hours ago.
fn tree(root: &Path, files: Files) {
    for (path, content) in files {
        write_whole(&root.join(path), content.as_bytes()).unwrap();
        age(&root.join(path), 10);
    }
}

fn age(file: &Path, hours: u64) {
    let time = SystemTime::now() - Duration::from_secs(hours * 3600);
    let file = File::options().write(true).open(file).unwrap();
    file.set_modified(time).unwrap();
}

/// Every file below a folder with its text.
fn content(root: &Path) -> BTreeMap<String, String> {
    let read = |path: PathBuf| {
        let name = path.to_string_lossy().replace('\\', "/");
        let text = String::from_utf8_lossy(&fs::read(root.join(path)).unwrap()).into_owned();
        // Written with the line ends of the system by PowerShell, and with a time.
        let text = match name.rsplit('/').next() {
            Some("version.txt") => text.trim().to_owned(),
            Some("checked.txt") => String::new(),
            _ => text,
        };
        (name, text)
    };
    let mut files = files_in(root).unwrap_or_default();
    // Only this launcher has these two.
    files.retain(|file| !file.ends_with(".lock") && !file.ends_with("files.json"));
    files.into_iter().map(read).collect()
}

fn settings(on: &[&str]) -> Settings {
    let mut s = Settings::read(&crate::ini::Document::parse(""));
    for m in &super::pins::pins().mods {
        s.set(&m.key, "Off");
    }
    for key in on {
        let (key, value) = key.split_once('=').unwrap_or((key, "On"));
        s.set(key, value);
    }
    s
}

struct Place {
    dir: files::TempDir,
    pages: Pages,
}

impl Place {
    fn new(name: &str) -> Self {
        let dir = files::TempDir::new(name).unwrap();
        let pages = Pages {
            dir: dir.path().join("web"),
            ..Pages::default()
        };
        fs::create_dir_all(&pages.dir).unwrap();
        Self { dir, pages }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("jaxe")
    }

    fn base(&self) -> Base {
        Base::testing(&self.root(), Arc::new(self.pages.clone()))
    }
}
