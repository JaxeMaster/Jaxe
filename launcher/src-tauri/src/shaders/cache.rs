//! The shader and pipeline cache: one shared folder for every jaxe install and version, `%LOCALAPPDATA%\jaxe\cache`.
//! Entries are named by a hash of the translator that made them, so versions share what did not change and never read
//! another's. An install's old `cache` moves there once; the `cache-pack` a release brings (precompiled shaders and
//! pipeline lists) is merged in once per version.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use super::folder;
use super::merge::{absorb, copy_newer, is_inside, overlap, real, same_drive};
use crate::ctx::Ctx;
use crate::files;
use crate::install::Install;
use crate::text;
use crate::transfer::saved;
use crate::ui::{Done, Kind, Stop, Ui};

/// `Initialize-Cache`: makes the cache folder, and brings an older install's cache over once.
pub fn initialize_cache(ctx: &Ctx, ui: &dyn Ui) -> Done {
    folder::settle(ctx, ui)?;
    let settings = ctx.settings();
    let mut cache = ctx.install.cache(&settings);
    let old = ctx.install.root.join("cache");
    fs::create_dir_all(&cache)?;
    let is_near = same_drive(&old, &cache).unwrap_or(true);
    match old_cache(&old, &cache, settings.get("CacheDir"), is_near) {
        Old::None => {}
        Old::Use => {
            let path = old.to_string_lossy();
            saved(ctx.change(&[("CacheDir", &path)]))?;
            cache = old;
        }
        // What cannot be moved now stays where it is and is tried again at the next start.
        Old::Move => {
            ui.step(text!("shaders.moving"), None);
            ignore_errors(absorb(&old, &cache, &|| ui.check()))?;
        }
    }
    add_pack(ctx, &cache, ui)
}

/// What to do with the `cache` folder of an install from before the shared one.
#[derive(Debug, PartialEq, Eq)]
enum Old {
    None,
    Use,
    Move,
}

fn old_cache(old: &Path, cache: &Path, own: &str, same_drive: bool) -> Old {
    // An install in %LOCALAPPDATA%\jaxe has the shared cache as its own cache folder: moving it into itself deleted
    // the whole cache at every start (minutes of compiling, nothing kept). A link can hide that, and CacheDir can name
    // a folder in the old one.
    if !old.is_dir() || overlap(old, cache).unwrap_or(true) {
        return Old::None;
    }
    // On another drive: used where it is (made the cache folder) instead of copying gigabytes across drives, which sat
    // at 0% for minutes and, left unfinished, started again at every start. Only while the shared cache has no
    // pipelines yet: one with them is kept, so nothing compiled is lost.
    let is_used = list_of(cache).exists();
    let is_filled = fs::read_dir(old).is_ok_and(|mut entries| entries.next().is_some());
    if !same_drive && !is_used && own.is_empty() && is_filled {
        return Old::Use;
    }
    Old::Move
}

/// The list of pipelines, which every used cache has.
fn list_of(cache: &Path) -> PathBuf {
    cache.join("pipelines").join("created-pipelines.bin")
}

fn add_pack(ctx: &Ctx, cache: &Path, ui: &dyn Ui) -> Done {
    let pack = ctx.install.root.join("cache-pack");
    let stamp = cache.join(format!("pack-merged-{}.txt", ctx.install.version()));
    if !pack.is_dir() || stamp.exists() {
        return Ok(());
    }
    ui.step(text!("shaders.adding"), None);
    if ignore_errors(copy_newer(&pack, cache, &|| ui.check())) == Ok(true) {
        let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S\r\n");
        files::write_whole(&stamp, now.to_string().as_bytes())?;
    }
    ui.check()
}

/// The game also starts without what could not be brought over; only the player's own stop ends the work.
fn ignore_errors(result: Done) -> Done<bool> {
    match result {
        Err(Stop::Cancelled) => Err(Stop::Cancelled),
        other => Ok(other.is_ok()),
    }
}

/// The cache folder, when it is one that can be moved.
pub(super) fn movable(ctx: &Ctx) -> Done<PathBuf> {
    let cache = ctx.install.cache(&ctx.settings());
    check_place(&ctx.install, &cache)?;
    Ok(cache)
}

/// Whether a folder can be the cache and nothing else: `CacheDir` typed into `jaxe.ini` could be a whole drive or the
/// saves. In jaxe's own folders it has to be one of those that the launcher makes for a cache.
pub(super) fn check_place(install: &Install, cache: &Path) -> Done {
    let place = real(cache)?;
    let own = [real(&install.root)?, real(&install.shared())?];
    let same = |a: &Path, b: &Path| {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    };
    let is_ours = own
        .iter()
        .flat_map(|folder| [folder.join("cache"), folder.join("jaxe-cache")])
        .any(|ours| same(&place, &ours));
    let mut is_right = cache.is_absolute() && place.parent().is_some();
    for folder in &own {
        is_right &= !is_inside(folder, &place)? && (is_ours || !is_inside(&place, folder)?);
    }
    match is_right {
        true => Ok(()),
        false => Err(text!("shaders.notACache", &cache.display()).into()),
    }
}

/// `Reset-Shaders`: the whole cache becomes a backup beside it, and the backup before that goes.
pub(super) fn reset(ctx: &Ctx, ui: &dyn Ui) -> Done {
    if !super::idle() {
        return Err(text!("shaders.closeBeforeReset").into());
    }
    folder::settle(ctx, ui)?;
    let old = set_aside(ctx, ui)?;
    // What a move has left somewhere must not come back into the new cache.
    folder::forget(ctx)?;
    ui.say(Kind::Info, vec![text!("msg.shaderReset", &old.display())]);
    Ok(())
}

const BACKUP: &str = "cache-old-";

fn set_aside(ctx: &Ctx, ui: &dyn Ui) -> Done<PathBuf> {
    let cache = movable(ctx)?;
    if !cache.is_dir() {
        return Err(text!("shaders.noCache").into());
    }
    // Renaming a link would leave the cache where it is.
    let is_linked = files::is_link(&cache);
    let cache = if is_linked { real(&cache)? } else { cache };
    let parent = cache.parent().unwrap_or(&cache);
    let old = parent.join(format!("{BACKUP}{}", files::stamp()));
    if old.exists() {
        return Err(io::Error::from(ErrorKind::AlreadyExists).into());
    }
    ui.step(text!("tool.Fix Shaders"), None);
    fs::rename(&cache, &old)?;
    if is_linked {
        // The link still leads to it.
        fs::create_dir(&cache)?;
    }
    for backup in backups(parent) {
        // The backup just made is the only one that counts; one that cannot go now goes the next time.
        if backup != old {
            let _ = fs::remove_dir_all(backup);
        }
    }
    Ok(old)
}

/// The backups of `Reset-Shaders` in a folder: their names end in a date and a time.
fn backups(parent: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(parent).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name.strip_prefix(BACKUP).is_some_and(is_stamp)
        })
        .map(|entry| entry.path())
        .collect()
}

fn is_stamp(text: &str) -> bool {
    text.len() == 15
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 => b == b'-',
            _ => b.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, SystemTime};

    use super::super::merge::tests::all;
    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Script;

    const LIST: &str = "pipelines/created-pipelines.bin";

    fn text(t: &Test, path: &str) -> Option<String> {
        fs::read_to_string(t.dir().join(path)).ok()
    }

    fn age(path: &Path, minutes: u64) {
        let time = SystemTime::now() - Duration::from_secs(minutes * 60);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    #[test]
    fn an_old_cache_moves_into_the_shared_one_which_keeps_what_it_has() {
        let t = testing::ctx("cache-move");
        t.file("jaxe/cache/shaders/0a/one", "old");
        t.file("jaxe/cache/shaders/0b/two", "old");
        t.file(&format!("jaxe/cache/{LIST}"), "old");
        t.file("local/jaxe/cache/shaders/0a/one", "shared");
        t.file(&format!("local/jaxe/cache/{LIST}"), "shared");
        initialize_cache(&t, &Script::default()).unwrap();
        assert!(!t.dir().join("jaxe/cache").exists());
        let shared = |path: &str| text(&t, &format!("local/jaxe/cache/{path}"));
        assert_eq!(shared("shaders/0a/one").unwrap(), "shared");
        assert_eq!(shared("shaders/0b/two").unwrap(), "old");
        assert_eq!(shared(LIST).unwrap(), "shared");
    }

    #[test]
    fn an_install_whose_own_cache_is_the_shared_one_keeps_it() {
        let t = testing::ctx("cache-same");
        let cache = t.dir().join("jaxe/cache");
        t.file("jaxe/cache/shaders/0a/one", "kept");
        // Written another way, as an editor may have left it.
        let own = format!("{}/", cache.display()).replace("jaxe/cache", "JAXE/./Cache");
        assert_eq!(old_cache(&cache, Path::new(&own), "", true), Old::None);
        t.ctx
            .change(&[("CacheDir", cache.to_str().unwrap())])
            .unwrap();
        initialize_cache(&t, &Script::default()).unwrap();
        assert_eq!(text(&t, "jaxe/cache/shaders/0a/one").unwrap(), "kept");
    }

    /// An install whose `cache` and the shared cache are one folder: `link` leads to `folder`.
    #[cfg(unix)]
    fn linked(name: &str, folder: &str, link: &str) -> Test {
        let t = testing::ctx(name);
        t.file(&format!("{folder}/shaders/0a/one"), "kept");
        t.file(&format!("{folder}/{LIST}"), "kept");
        let link = t.dir().join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(t.dir().join(folder), link).unwrap();
        t
    }

    #[cfg(unix)]
    #[test]
    fn an_old_cache_that_is_the_shared_one_through_a_link_loses_nothing() {
        let (old, shared) = ("jaxe/cache", "local/jaxe/cache");
        for (folder, link) in [
            (shared, old),
            (old, shared),
            // Only a part of it.
            ("local/jaxe/cache/pipelines", old),
            ("jaxe/cache/pipelines", shared),
        ] {
            let t = linked("cache-linked", folder, link);
            initialize_cache(&t, &Script::default()).unwrap();
            assert_eq!(all(&t.dir().join(folder)).len(), 2, "{link} to {folder}");
            assert!(files::is_link(&t.dir().join(link)));
        }
    }

    #[test]
    fn a_cache_inside_the_old_one_or_around_it_is_used_and_nothing_moves() {
        for own in ["jaxe/cache/mine", "jaxe"] {
            let t = testing::ctx("cache-inside");
            t.file("jaxe/cache/shaders/0a/one", "kept");
            let dir = t.dir().join(own);
            t.ctx
                .change(&[("CacheDir", dir.to_str().unwrap())])
                .unwrap();
            initialize_cache(&t, &Script::default()).unwrap();
            assert_eq!(all(&t.dir().join("jaxe/cache")).len(), 1, "{own}");
            assert!(dir.is_dir());
        }
    }

    #[test]
    fn an_old_cache_on_another_drive_is_used_there_until_the_shared_one_has_pipelines() {
        let t = testing::ctx("cache-drive");
        let (old, cache) = (t.dir().join("jaxe/cache"), t.dir().join("shared"));
        fs::create_dir_all(&old).unwrap();
        assert_eq!(old_cache(&old, &cache, "", false), Old::Move, "empty");
        t.file("jaxe/cache/shaders/0a/one", "x");
        assert_eq!(old_cache(&old, &cache, "", false), Old::Use);
        assert_eq!(old_cache(&old, &cache, "", true), Old::Move);
        assert_eq!(old_cache(&old, &cache, "E:\\jaxe-cache", false), Old::Move);
        t.file(&format!("shared/{LIST}"), "x");
        assert_eq!(old_cache(&old, &cache, "", false), Old::Move);
    }

    #[test]
    fn a_pack_is_merged_once_per_version_and_newer_files_of_the_cache_stay() {
        let t = testing::ctx("cache-pack");
        t.file("jaxe/version.txt", "2026.12.24.1");
        let old = t.file("jaxe/cache-pack/lists/older", "pack");
        t.file("jaxe/cache-pack/lists/newer", "pack");
        t.file("jaxe/cache-pack/shaders/0a/one", "pack");
        t.file("local/jaxe/cache/lists/older", "own");
        let own = t.file("local/jaxe/cache/lists/newer", "own");
        age(&old, 9);
        age(&own, 9);
        initialize_cache(&t, &Script::default()).unwrap();
        let cache = |path: &str| text(&t, &format!("local/jaxe/cache/{path}"));
        assert_eq!(cache("lists/older").unwrap(), "own");
        assert_eq!(cache("lists/newer").unwrap(), "pack");
        assert_eq!(cache("shaders/0a/one").unwrap(), "pack");
        assert!(cache("pack-merged-2026.12.24.1.txt").is_some());
        assert!(t.dir().join("jaxe/cache-pack/shaders/0a/one").is_file());

        fs::remove_dir_all(t.dir().join("local/jaxe/cache/shaders")).unwrap();
        initialize_cache(&t, &Script::default()).unwrap();
        assert_eq!(cache("shaders/0a/one"), None);
        t.file("jaxe/version.txt", "2026.12.25.1");
        initialize_cache(&t, &Script::default()).unwrap();
        assert_eq!(cache("shaders/0a/one").unwrap(), "pack");
    }

    #[test]
    fn a_pack_that_could_not_be_merged_whole_is_tried_again() {
        let t = testing::ctx("cache-pack-half");
        t.file("jaxe/cache-pack/shaders/0a/one", "pack");
        let block = t.file("local/jaxe/cache/shaders", "a file in the way");
        initialize_cache(&t, &Script::default()).unwrap();
        let stamps = || {
            fs::read_dir(t.dir().join("local/jaxe/cache"))
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("pack-merged-"))
                .count()
        };
        assert_eq!(stamps(), 0);
        fs::remove_file(block).unwrap();
        initialize_cache(&t, &Script::default()).unwrap();
        assert_eq!(stamps(), 1);
    }

    #[test]
    fn a_move_that_is_cancelled_or_blocked_loses_no_file() {
        let t = testing::ctx("cache-cancel");
        t.file("jaxe/cache/shaders/0a/one", "old");
        t.file("jaxe/cache/images/x", "old");
        t.file("local/jaxe/cache/images", "a file in the way");
        let ui = Script::default();
        ui.stop.store(true, Ordering::Relaxed);
        assert_eq!(initialize_cache(&t, &ui), Err(Stop::Cancelled));
        assert!(text(&t, "jaxe/cache/shaders/0a/one").is_some());

        initialize_cache(&t, &Script::default()).unwrap();
        assert_eq!(text(&t, "local/jaxe/cache/shaders/0a/one").unwrap(), "old");
        assert_eq!(text(&t, "jaxe/cache/images/x").unwrap(), "old");
        assert_eq!(
            text(&t, "local/jaxe/cache/images").unwrap(),
            "a file in the way"
        );
    }

    #[test]
    fn a_reset_keeps_one_backup_and_nothing_of_the_players_own_goes() {
        let t = testing::ctx("cache-reset");
        t.file("local/jaxe/cache/shaders/0a/one", "now");
        t.file("local/jaxe/cache-old-20250101-120000/x", "before");
        t.file("local/jaxe/cache-old-mine/x", "mine");
        t.file("local/jaxe/data/save", "mine");
        let old = set_aside(&t, &Script::default()).unwrap();
        assert_eq!(fs::read(old.join("shaders/0a/one")).unwrap(), b"now");
        let mut left: Vec<_> = fs::read_dir(t.dir().join("local/jaxe"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let name = old.file_name().unwrap().to_str().unwrap();
        assert_eq!(left, [name, "cache-old-mine", "data"]);
        assert_eq!(
            set_aside(&t, &Script::default()),
            Err(text!("shaders.noCache").into())
        );
    }

    #[test]
    fn a_cache_setting_that_names_more_than_a_cache_is_left_alone() {
        let t = testing::ctx("cache-odd");
        for odd in [
            Path::new("/"),
            t.dir(),
            &t.ctx.install.root,
            Path::new("cache"),
        ] {
            let odd = odd.to_str().unwrap();
            t.ctx.change(&[("CacheDir", odd)]).unwrap();
            let end = set_aside(&t, &Script::default());
            assert_eq!(end, Err(text!("shaders.notACache", odd).into()));
        }
        assert!(t.ctx.install.root.join("jaxe.ps1").is_file());
    }

    #[test]
    fn of_the_launchers_own_folders_only_the_caches_can_be_set_aside() {
        let t = testing::ctx("cache-own");
        t.file("local/jaxe/data/save", "mine");
        t.file("jaxe/bin/jaxe.exe", "engine");
        #[cfg(unix)]
        std::os::unix::fs::symlink(t.dir().join("local/jaxe/data"), t.dir().join("alias")).unwrap();
        for odd in [
            "local/jaxe/data",
            "local/jaxe",
            "jaxe/bin",
            "jaxe/bin/cache",
            #[cfg(unix)]
            "alias",
        ] {
            let odd = t.dir().join(odd);
            t.ctx
                .change(&[("CacheDir", odd.to_str().unwrap())])
                .unwrap();
            let refused = Err(text!("shaders.notACache", &odd.display()).into());
            assert_eq!(set_aside(&t, &Script::default()), refused);
        }
        assert_eq!(text(&t, "local/jaxe/data/save").unwrap(), "mine");
        for own in [
            "local/jaxe/cache",
            "local/jaxe/jaxe-cache",
            "jaxe/cache",
            "drive/any",
        ] {
            t.file(&format!("{own}/{LIST}"), "x");
            let own = t.dir().join(own);
            t.ctx
                .change(&[("CacheDir", own.to_str().unwrap())])
                .unwrap();
            let old = set_aside(&t, &Script::default()).unwrap();
            assert!(!own.exists() && old.join(LIST).is_file());
            // The next one may get the same second as its name.
            fs::remove_dir_all(old).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_reset_empties_the_folder_that_a_linked_cache_leads_to() {
        let t = linked("cache-reset-link", "drive/mine", "local/jaxe/cache");
        let old = set_aside(&t, &Script::default()).unwrap();
        assert_eq!(all(&old).len(), 2);
        assert_eq!(old.parent(), real(&t.dir().join("drive")).ok().as_deref());
        let cache = t.dir().join("local/jaxe/cache");
        assert!(files::is_link(&cache) && cache.is_dir() && all(&cache).is_empty());
    }
}
