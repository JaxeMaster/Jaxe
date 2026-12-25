//! How much the shader cache takes and how many mods are there: `Update-Status`. The folders are measured on a thread of
//! their own, for a cache can have a hundred thousand files.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, thread};

use serde::Serialize;

use crate::ctx::Ctx;
use crate::saves;

/// Coming back to the window measures again when it was not done for this long.
const FRESH: Duration = Duration::from_secs(20);

/// Bytes of the cache's parts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Sizes {
    shaders: u64,
    pipelines: u64,
    dstorage: u64,
    other: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// `None` when the folder could not be read to its end.
    pub cache: Option<Sizes>,
    pub dll: usize,
    pub luau: usize,
}

#[derive(Default)]
struct Seen {
    /// The cache folder that was measured, and when.
    done: Option<(PathBuf, Instant)>,
    found: Found,
    /// Counts up with every measuring that starts: a later one replaces one that is not finished.
    run: u64,
    working: bool,
}

#[derive(Default)]
pub struct Status(Mutex<Seen>);

impl Status {
    fn lock(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `playStatus`, for the lines under the hardware.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Told {
    /// The folder was measured; `cache` without it is still being measured, not unknown.
    measured: bool,
    cache: Option<Sizes>,
    /// Files in `mods` and scripts of the mod menu, with 0 for what is off.
    dll: usize,
    luau: usize,
    mods_off: bool,
    menu_off: bool,
    /// The save profile's name, unless it is the default one.
    saves: Option<String>,
}

/// `Set-StatusLine`.
pub fn tell(ctx: &Ctx) {
    let settings = ctx.settings();
    let (mods_off, menu_off) = (settings.is("Mods", "Off"), !settings.on("ModMenu"));
    let saves = (saves::active_identity(ctx) != "default").then(|| saves::identity_name(ctx));
    let seen = ctx.play.status.lock();
    let told = Told {
        measured: seen.done.is_some(),
        cache: seen.found.cache.clone().filter(|_| seen.done.is_some()),
        dll: if mods_off { 0 } else { seen.found.dll },
        luau: if menu_off { 0 } else { seen.found.luau },
        mods_off,
        menu_off,
        saves,
    };
    // Under the lock, so that an older line does not come after a newer one.
    ctx.fact("playStatus", &told);
}

/// The first time, and when the cache has moved to another folder.
pub fn measure_if_due(ctx: &Arc<Ctx>) {
    let cache = ctx.install.cache(&ctx.settings());
    let due = {
        let seen = ctx.play.status.lock();
        !seen.working && seen.done.as_ref().is_none_or(|(dir, _)| *dir != cache)
    };
    if due {
        measure(ctx, cache);
    }
}

/// The player looks at the window again. `again`: after work on the cache, however short ago it was measured.
pub fn look(ctx: &Arc<Ctx>, again: bool) {
    let stale = {
        let seen = ctx.play.status.lock();
        !seen.working
            && seen
                .done
                .as_ref()
                .is_none_or(|(_, at)| at.elapsed() >= FRESH)
    };
    if again {
        measure(ctx, ctx.install.cache(&ctx.settings()));
    } else if stale {
        remeasure(ctx, ctx.install.cache(&ctx.settings()));
    }
    ctx.touch();
}

/// Forgets the old sizes, which are of another folder or of files that are gone.
fn measure(ctx: &Arc<Ctx>, cache: PathBuf) {
    ctx.play.status.lock().done = None;
    tell(ctx);
    remeasure(ctx, cache);
}

fn remeasure(ctx: &Arc<Ctx>, cache: PathBuf) {
    let run = {
        let mut seen = ctx.play.status.lock();
        seen.run += 1;
        seen.working = true;
        seen.run
    };
    let ctx = ctx.clone();
    thread::spawn(move || {
        let found = find(&cache, &ctx.install.root, &ctx.install.bin());
        {
            let mut seen = ctx.play.status.lock();
            if seen.run != run {
                return;
            }
            seen.done = Some((cache, Instant::now()));
            seen.found = found;
            seen.working = false;
        }
        tell(&ctx);
    });
}

pub fn find(cache: &Path, root: &Path, bin: &Path) -> Found {
    let ends = |path: &Path, extensions: &[&str]| {
        let own = path.extension().and_then(|e| e.to_str());
        own.is_some_and(|own| extensions.iter().any(|e| e.eq_ignore_ascii_case(own)))
    };
    let mods = files(&root.join("mods"));
    let mut luau = 0;
    let mut add = |path: &Path, _| luau += usize::from(ends(path, &["luau"]));
    let mut scripts = Walk::new(&mut add);
    // Get-ChildItem -Recurse passes linked folders by, in Windows PowerShell too.
    scripts.follows = false;
    // A folder that cannot be read counts as empty here, as with -ErrorAction SilentlyContinue.
    scripts.folder(&bin.join("scripts"));
    Found {
        cache: sizes(cache),
        dll: mods.iter().filter(|p| ends(p, &["dll", "asi"])).count(),
        luau,
    }
}

/// The files right in a folder.
fn files(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|e| e.path()).filter(|p| p.is_file()).collect()
}

/// Every file under a folder with its length. Links and junctions are followed, as .NET does: a player can have moved a
/// part of the cache to another drive.
struct Walk<'a> {
    each: &'a mut dyn FnMut(&Path, u64),
    /// Goes into linked folders.
    follows: bool,
    /// Where the links lie that led to the folder at hand.
    links: Vec<PathBuf>,
    /// Everything could be read.
    whole: bool,
}

impl<'a> Walk<'a> {
    fn new(each: &'a mut dyn FnMut(&Path, u64)) -> Self {
        Self {
            each,
            follows: true,
            links: vec![],
            whole: true,
        }
    }

    fn folder(&mut self, dir: &Path) {
        let Ok(entries) = fs::read_dir(dir) else {
            self.whole = false;
            return;
        };
        for entry in entries {
            // Of the entry itself, which Windows has at hand from reading the folder.
            match entry.and_then(|entry| Ok((entry.path(), entry.metadata()?))) {
                Ok((path, about)) => self.entry(&path, &about),
                Err(_) => self.whole = false,
            }
        }
    }

    fn entry(&mut self, path: &Path, about: &Metadata) {
        if about.is_dir() {
            self.folder(path);
        } else if links_folder(path, about) {
            if self.follows {
                self.link(path);
            }
        } else {
            (self.each)(path, about.len());
        }
    }

    fn link(&mut self, path: &Path) {
        // Some drives cannot say it. Windows then ends a circle itself, with an error.
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let target = real(path);
        self.links.push(real(path.parent().unwrap_or(path)));
        // A folder that holds one of the links on the way here would lead here again.
        if !self.links.iter().any(|link| link.starts_with(&target)) {
            self.folder(path);
        }
        self.links.pop();
    }
}

/// Whether this is a link or a junction to a folder, also to one that is not there now.
#[cfg(windows)]
fn links_folder(_: &Path, about: &Metadata) -> bool {
    std::os::windows::fs::FileTypeExt::is_symlink_dir(&about.file_type())
}

#[cfg(not(windows))]
fn links_folder(path: &Path, about: &Metadata) -> bool {
    about.is_symlink() && path.is_dir()
}

/// Sorted by the folder at the top. A cache that is not there yet is empty.
fn sizes(cache: &Path) -> Option<Sizes> {
    let mut sizes = Sizes::default();
    if !cache.is_dir() {
        return Some(sizes);
    }
    for entry in fs::read_dir(cache).ok()? {
        let entry = entry.ok()?;
        let (path, about) = (entry.path(), entry.metadata().ok()?);
        let folder = about.is_dir() || links_folder(&path, &about);
        let part = match &*entry.file_name().to_string_lossy().to_lowercase() {
            "shaders" if folder => &mut sizes.shaders,
            "pipelines" if folder => &mut sizes.pipelines,
            "dstorage" if folder => &mut sizes.dstorage,
            _ => &mut sizes.other,
        };
        let mut add = |_: &Path, length| *part += length;
        let mut walk = Walk::new(&mut add);
        walk.entry(&path, &about);
        if !walk.whole {
            return None;
        }
    }
    Some(sizes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};
    use serde_json::{Value, json};

    fn wait(test: &Test, done: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let told = test.facts().get("playStatus").cloned().unwrap_or_default();
            if done(&told) {
                return told;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{told}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_cache_is_sorted_by_its_top_folders_and_mods_by_what_is_on() {
        let test = testing::ctx("play-status");
        test.file("local/jaxe/cache/Shaders/a/b.bin", "12345");
        test.file("local/jaxe/cache/pipelines/c.bin", "123");
        test.file("local/jaxe/cache/other/d.bin", "12");
        test.file("local/jaxe/cache/top.bin", "1");
        for name in ["mods/a.DLL", "mods/b.asi", "mods/c.txt", "mods/sub/d.dll"] {
            test.file(&format!("jaxe/{name}"), "");
        }
        test.file("jaxe/bin/scripts/x/one.luau", "");
        measure_if_due(&test.ctx);
        let told = wait(&test, |t| t["measured"] == true);
        assert_eq!(
            told["cache"],
            json!({ "shaders": 5, "pipelines": 3, "dstorage": 0, "other": 3 })
        );
        assert_eq!(
            (&told["dll"], &told["menuOff"]),
            (&json!(2), &json!(!test.settings().on("ModMenu")))
        );
        test.change(&[("Mods", "Off"), ("ModMenu", "On")]).unwrap();
        tell(&test);
        let told = wait(&test, |t| t["modsOff"] == true);
        assert_eq!((&told["dll"], &told["luau"]), (&json!(0), &json!(1)));
    }

    #[test]
    fn a_cache_in_another_folder_is_measured_anew() {
        let test = testing::ctx("play-status-moved");
        measure_if_due(&test.ctx);
        let told = wait(&test, |t| t["measured"] == true);
        assert_eq!(told["cache"]["other"], 0);
        let own = test.file("own/x.bin", "1234");
        let dir = own.parent().unwrap().to_str().unwrap().to_owned();
        test.change(&[("CacheDir", &dir)]).unwrap();
        measure_if_due(&test.ctx);
        wait(&test, |t| t["cache"]["other"] == 4);
        // Looking again so soon measures nothing, until something worked on the cache.
        test.file("own/y.bin", "1");
        look(&test.ctx, false);
        assert!(!test.play.status.lock().working);
        look(&test.ctx, true);
        wait(&test, |t| t["cache"]["other"] == 5);
    }

    #[test]
    fn linked_folders_count_but_never_go_round_in_circles() {
        let test = testing::ctx("play-status-links");
        let dir = test.dir().to_owned();
        let cache = dir.join("local/jaxe/cache");
        test.file("local/jaxe/cache/pipelines/a.bin", "1");
        test.file("elsewhere/deep/b.bin", "22");
        test.file("other/c.bin", "4444");
        test.file("other/c.luau", "");
        let link = |to: &str, at: &str| testing::link(&dir.join(to), &dir.join(at));
        // A part of the cache on another drive, and a folder further down.
        link("elsewhere", "local/jaxe/cache/shaders");
        link("other", "local/jaxe/cache/pipelines/more");
        assert_eq!(
            sizes(&cache).unwrap(),
            Sizes {
                shaders: 2,
                pipelines: 5,
                ..Sizes::default()
            }
        );
        test.file("scripts/own/a.luau", "");
        link("other", "scripts/more");
        assert_eq!(find(&cache, &dir, &dir).luau, 1, "only the own one");
        // To itself, to the cache from outside it, and two that lead to each other.
        link(
            "local/jaxe/cache/pipelines",
            "local/jaxe/cache/pipelines/again",
        );
        link("local/jaxe/cache", "elsewhere/deep/back");
        link("other", "elsewhere/other");
        link("elsewhere", "other/elsewhere");
        let found = sizes(&cache).unwrap();
        assert!((2..100).contains(&found.shaders) && (5..100).contains(&found.pipelines));
    }

    #[cfg(unix)]
    #[test]
    fn a_cache_that_cannot_be_read_to_its_end_has_no_known_size() {
        use std::os::unix::fs::PermissionsExt;
        let test = testing::ctx("play-status-locked");
        test.file("local/jaxe/cache/shaders/a.bin", "12345");
        let locked = test.dir().join("local/jaxe/cache/pipelines");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o0)).unwrap();
        measure_if_due(&test.ctx);
        let told = wait(&test, |t| t["measured"] == true);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(told["cache"].is_null());
    }
}
