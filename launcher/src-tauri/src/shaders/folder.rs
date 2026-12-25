//! The tool Shader Cache Folder: `Merge-Tree $Cache $new $true` and `CacheDir`. The whole cache is brought beside its
//! new place first and gets there by renaming; then the setting changes, and only then the old one goes. What is being
//! done is written down before, so a move that something ended is finished or taken back at the next start.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::cache::{check_place, movable};
use super::merge::{absorb, copy_all, is_same, overlap, rename};
use crate::ctx::Ctx;
use crate::ini::Document;
use crate::settings::Settings;
use crate::text;
use crate::transfer::{new_name, saved};
use crate::ui::{Done, Kind, Pick, Picked, Stop, Ui};

pub(super) fn change(ctx: &Ctx, ui: &dyn Ui) -> Done {
    check_idle()?;
    let is_whole = settle(ctx, ui)?;
    let cache = movable(ctx)?;
    if !is_whole {
        return Err(text!("shaders.moveStuck", &cache.display()).into());
    }
    let picked = ui
        .pick(Pick {
            what: Picked::Folder,
            title: Some(text!("msg.pickCache", &cache.display())),
            ..Pick::default()
        })
        .ok_or(Stop::Cancelled)?;
    // The game may have been started meanwhile.
    check_idle()?;
    let new = picked.join("jaxe-cache");
    if is_same(&new, &cache)? {
        return Ok(());
    }
    move_to(ctx, ui, &cache, &new)?;
    ui.say(Kind::Info, vec![text!("msg.cacheMoved", &new.display())]);
    Ok(())
}

fn check_idle() -> Done {
    match super::idle() {
        true => Ok(()),
        false => Err(text!("shaders.closeGame").into()),
    }
}

fn move_to(ctx: &Ctx, ui: &dyn Ui, cache: &Path, new: &Path) -> Done {
    for folder in [cache, new] {
        if fs::symlink_metadata(folder).is_ok_and(|m| !m.is_dir()) {
            return Err(text!("shaders.linked", &folder.display()).into());
        }
    }
    if overlap(cache, new)? {
        return Err(text!("shaders.insideCache").into());
    }
    check_place(&ctx.install, new)?;
    if !cache.is_dir() {
        let is_there = new.exists();
        fs::create_dir_all(new)?;
        return switch(ctx, new).inspect_err(|_| {
            if !is_there {
                let _ = fs::remove_dir(new);
            }
        });
    }
    let work = Move {
        from: cache.to_owned(),
        to: new.to_owned(),
        id: new_name(),
    };
    let mut lock = claim(ctx, File::options().create(true))?;
    lock.set_len(0)?;
    lock.write_all(&serde_json::to_vec_pretty(&work).map_err(io::Error::from)?)?;
    lock.sync_all()?;
    let Err(stop) = work.run(ctx, ui) else {
        // The cache is complete and in use. What cannot go now goes at the next start.
        let _ = work.finish(ctx, &|| ui.check());
        return Ok(());
    };
    ui.step(text!("shaders.movingBack"), None);
    work.take_back(ctx, &|| Ok(()))?;
    match stop {
        Stop::Cancelled => Err(Stop::Cancelled),
        Stop::Failed(why) => {
            let mut lines = vec![text!("shaders.moveFailed")];
            lines.extend(why);
            Err(Stop::Failed(lines))
        }
    }
}

fn switch(ctx: &Ctx, new: &Path) -> Done {
    let path = new.to_str().ok_or(ErrorKind::InvalidFilename);
    saved(ctx.change(&[("CacheDir", path.map_err(io::Error::from)?)]))
}

/// Ends a move that did not end by itself. False when a part of the cache could not go back yet: it can be used, and the
/// rest comes the next time. Fails when there is none to use.
pub(super) fn settle(ctx: &Ctx, ui: &dyn Ui) -> Done<bool> {
    if !record(ctx).exists() {
        return Ok(true);
    }
    let mut lock = claim(ctx, &mut File::options())?;
    let mut text = vec![];
    lock.read_to_end(&mut text)?;
    let work = match serde_json::from_slice::<Move>(&text) {
        // Its drive may be back the next time.
        Ok(work) if !work.to.parent().is_some_and(Path::is_dir) => return Ok(true),
        Ok(work) => work,
        // It is written before anything moves.
        Err(_) => return forget(ctx).map(|()| true),
    };
    ui.step(text!("shaders.moving"), None);
    // Not `ctx.settings()`: they are the defaults when the file cannot be read, and it may name the new folder.
    let settings = Settings::read(&Document::decode(&fs::read(ctx.install.ini())?));
    let cache = ctx.install.cache(&settings);
    let is_moved = is_same(&cache, &work.to)?;
    let result = match is_moved {
        true => work.finish(ctx, &|| ui.check()),
        false => work.take_back(ctx, &|| ui.check()),
    };
    match result {
        // What is left of a move that came to its end only takes room.
        Err(Stop::Failed(_)) if cache.is_dir() => Ok(is_moved),
        result => result.map(|()| true),
    }
}

/// The file that says what is being done, for as long as something of it is left.
fn record(ctx: &Ctx) -> PathBuf {
    ctx.install.root.join("cache-move.json")
}

/// Opens the record for this launcher alone: a second one must neither take back a move that goes on nor start the game.
fn claim(ctx: &Ctx, options: &mut OpenOptions) -> Done<File> {
    let file = options.read(true).write(true).open(record(ctx))?;
    let start = Instant::now();
    while let Err(TryLockError::WouldBlock) = file.try_lock() {
        // The system may free the lock of a launcher that ended a moment later.
        if start.elapsed() > Duration::from_secs(1) {
            return Err(text!("shaders.beingMoved").into());
        }
        sleep(Duration::from_millis(50));
    }
    // Any other error: a drive that has no locks.
    Ok(file)
}

/// Leaves what a move has not ended yet as it is.
pub(super) fn forget(ctx: &Ctx) -> Done {
    match fs::remove_file(record(ctx)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A move of the cache. How far it came shows in the folders beside `to` that have its `id` in their names.
#[derive(Serialize, Deserialize)]
struct Move {
    from: PathBuf,
    to: PathBuf,
    id: String,
}

impl Move {
    fn beside(&self, what: &str) -> PathBuf {
        let mut name = self.to.as_os_str().to_owned();
        name.push(format!(".{}.{what}", self.id));
        name.into()
    }

    /// A copy that is not complete: `from` still is.
    fn part(&self) -> PathBuf {
        self.beside("part")
    }

    /// The complete cache before it gets its name.
    fn ready(&self) -> PathBuf {
        self.beside("ready")
    }

    /// What the player had in `to`. It is there, maybe empty, from before `ready` becomes `to`.
    fn before(&self) -> PathBuf {
        self.beside("before")
    }

    /// Brings the cache to its new place and changes the setting.
    fn run(&self, ctx: &Ctx, ui: &dyn Ui) -> Done {
        ui.step(text!("shaders.moving"), None);
        ui.check()?;
        // This fails to another drive, and when something in it is open: both can still be copied.
        if rename(&self.from, &self.ready()).is_err() {
            copy_all(&self.from, &self.part(), ui)?;
            ui.check()?;
            rename(&self.part(), &self.ready())?;
        }
        ui.check()?;
        match self.to.exists() {
            true => rename(&self.to, &self.before())?,
            false => fs::create_dir(self.before())?,
        }
        ui.check()?;
        rename(&self.ready(), &self.to)?;
        ui.check()?;
        switch(ctx, &self.to)
    }

    /// The setting names `to`: what is elsewhere joins it. The files of a copy are there already and go.
    fn finish(&self, ctx: &Ctx, go_on: &dyn Fn() -> Done) -> Done {
        for rest in [&self.ready(), &self.from, &self.before()] {
            absorb(rest, &self.to, go_on)?;
        }
        self.remove_part(go_on)?;
        forget(ctx)
    }

    /// The setting names `from`: everything goes back to where it was.
    fn take_back(&self, ctx: &Ctx, go_on: &dyn Fn() -> Done) -> Done {
        self.go_back(ctx, go_on).map_err(|stop| match stop {
            Stop::Cancelled => Stop::Cancelled,
            Stop::Failed(_) => text!("shaders.moveStuck", &self.from.display()).into(),
        })
    }

    fn go_back(&self, ctx: &Ctx, go_on: &dyn Fn() -> Done) -> Done {
        go_on()?;
        let (ready, before) = (self.ready(), self.before());
        if before.exists() && !ready.exists() && self.to.exists() {
            rename(&self.to, &ready)?;
            go_on()?;
        }
        absorb(&ready, &self.from, go_on)?;
        go_on()?;
        // One that is empty was made for a player who had nothing there.
        if before.exists() && fs::remove_dir(&before).is_err() {
            rename(&before, &self.to)?;
        }
        self.remove_part(go_on)?;
        forget(ctx)
    }

    /// Removes a copy that was never complete.
    fn remove_part(&self, go_on: &dyn Fn() -> Done) -> Done {
        go_on()?;
        if self.part().exists() {
            fs::remove_dir_all(self.part())?;
            go_on()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::thread;

    use super::super::cache::initialize_cache;
    use super::super::merge::tests::{OTHER_DRIVE, all};
    use super::*;
    use crate::testing::{self, Test};
    use crate::text::Text;
    use crate::ui::{Question, Script};

    type Files = Vec<(String, String)>;

    /// An install with a cache in use, and a folder with one the player used before.
    struct Case {
        t: Test,
        cache: PathBuf,
        new: PathBuf,
        now: Files,
        before: Files,
    }

    fn case(name: &str, has_before: bool, other_drive: bool) -> Case {
        let t = testing::ctx(name);
        t.file("local/jaxe/cache/pipelines/created-pipelines.bin", "now");
        t.file("local/jaxe/cache/shaders/0a/one", "now");
        t.file("local/jaxe/cache/shaders/0b/two", "now");
        fs::create_dir_all(t.dir().join("drive")).unwrap();
        if has_before {
            t.file("drive/jaxe-cache/pipelines/created-pipelines.bin", "old");
            t.file("drive/jaxe-cache/shaders/0c/three", "old");
        }
        OTHER_DRIVE.set(other_drive.then(|| t.dir().join("drive")));
        // Spelled as the launcher does, which shows these paths.
        let cache = t.dir().join("local").join("jaxe").join("cache");
        let new = t.dir().join("drive").join("jaxe-cache");
        let (now, before) = (all(&cache), all(&new));
        Case {
            t,
            cache,
            new,
            now,
            before,
        }
    }

    impl Case {
        fn go(&self, ui: &dyn Ui) -> Done {
            move_to(&self.t, ui, &self.cache, &self.new)
        }

        fn setting(&self) -> String {
            self.t.settings().get("CacheDir").to_owned()
        }

        /// Nothing beside the two folders, and no record.
        fn is_tidy(&self) -> bool {
            let there = fs::read_dir(self.t.dir().join("drive")).unwrap().flatten();
            let extra = there.filter(|e| e.path() != self.new).count();
            extra == 0 && !record(&self.t).exists()
        }

        fn check_as_before(&self) {
            assert_eq!(all(&self.cache), self.now);
            assert_eq!(all(&self.new), self.before);
            assert_eq!(self.new.exists(), !self.before.is_empty());
            assert_eq!(self.setting(), "");
            assert!(self.is_tidy());
        }

        /// The cache in use wins over the one from before.
        fn check_moved(&self) {
            let mut both = self.now.clone();
            let is_new = |(name, _): &&(String, String)| both.iter().all(|(n, _)| n != name);
            let more: Files = self.before.iter().filter(is_new).cloned().collect();
            both.extend(more);
            both.sort();
            assert_eq!(all(&self.new), both);
            assert!(!self.cache.exists());
            assert_eq!(self.setting(), self.new.to_str().unwrap());
            assert!(self.is_tidy());
        }
    }

    /// The kinds of moves: with and without a folder there, on one drive and across. Beside each other, because every
    /// flush waits for the drive.
    fn each(name: &str, test: impl Fn(&Case) + Sync) {
        let kinds = [(false, false), (true, false), (false, true), (true, true)];
        thread::scope(|scope| {
            for (i, (has_before, other_drive)) in kinds.into_iter().enumerate() {
                let test = &test;
                let run = move || test(&case(&format!("{name}-{i}"), has_before, other_drive));
                scope.spawn(run);
            }
        });
    }

    #[test]
    fn the_cache_moves_with_all_it_has_and_the_setting_follows() {
        each("folder-move", |case| {
            case.go(&Script::default()).unwrap();
            case.check_moved();
        });
    }

    /// Where the launcher looks whether the player gave up for the nth time, its process ends or the player does so.
    struct Ends {
        checks: AtomicUsize,
        dies: bool,
    }

    impl Ends {
        /// What `work` returned, `None` when it died.
        fn at(moment: usize, dies: bool, work: impl FnOnce(&dyn Ui) -> Done) -> Option<Done> {
            let checks = AtomicUsize::new(moment);
            let ui = Self { checks, dies };
            catch_unwind(AssertUnwindSafe(|| work(&ui))).ok()
        }
    }

    impl Ui for Ends {
        fn step(&self, _: Text, _: Option<f64>) {}

        fn ask(&self, _: Question) -> Option<usize> {
            None
        }

        fn toast(&self, _: &'static str, _: Text) {}

        fn pick(&self, _: Pick) -> Option<PathBuf> {
            None
        }

        fn cancelled(&self) -> bool {
            let next = |n: usize| Some(n.saturating_sub(1));
            let left = self.checks.fetch_update(Relaxed, Relaxed, next);
            let is_now = left == Ok(0);
            if is_now && self.dies {
                resume_unwind(Box::new("dead"));
            }
            is_now
        }
    }

    /// Runs a move that ends at each moment, and what `then` does after it, on a new case for each.
    fn at_each_moment(name: &str, dies: bool, then: impl Fn(&Case, usize, Option<Done>) + Sync) {
        each(name, |first| {
            let has_before = !first.before.is_empty();
            let other_drive = OTHER_DRIVE.with_borrow(Option::is_some);
            let mut ends = [0, 0];
            for moment in 0.. {
                let name = format!("{name}-{has_before}-{other_drive}");
                let case = case(&name, has_before, other_drive);
                let end = Ends::at(moment, dies, |ui| case.go(ui));
                let is_whole = end == Some(Ok(())) && case.is_tidy();
                then(&case, moment, end);
                match case.setting().is_empty() {
                    true => case.check_as_before(),
                    false => case.check_moved(),
                }
                ends[usize::from(case.setting().is_empty())] += 1;
                if is_whole {
                    break;
                }
            }
            assert!(ends[0] > 1 && ends[1] > 3, "{ends:?}");
        });
    }

    #[test]
    fn a_launcher_that_ends_at_any_moment_leaves_one_whole_cache_for_the_next_start() {
        at_each_moment("folder-dies", true, |case, moment, _| {
            // The next start may end early as well.
            for again in [moment / 3, moment / 2] {
                Ends::at(again, true, |ui| settle(&case.t, ui).map(drop));
            }
            initialize_cache(&case.t, &Script::default()).unwrap();
        });
    }

    #[test]
    fn a_player_who_gives_up_gets_everything_back() {
        at_each_moment("folder-cancel", false, |case, _, end| {
            if end == Some(Err(Stop::Cancelled)) {
                return case.check_as_before();
            }
            // Too late: the new folder is in use, and what is left goes at the next start.
            assert_eq!(end, Some(Ok(())));
            settle(&case.t, &Script::default()).unwrap();
        });
    }

    #[test]
    fn a_setting_that_cannot_be_saved_leaves_both_folders_as_they_were() {
        each("folder-unsaved", |case| {
            fs::remove_file(case.t.install.ini()).unwrap();
            let lines = vec![text!("shaders.moveFailed"), text!("app.missing")];
            assert_eq!(case.go(&Script::default()), Err(Stop::Failed(lines)));
            case.check_as_before();

            // The same without a cache yet.
            fs::remove_dir_all(&case.cache).unwrap();
            let missing = Err(text!("app.missing").into());
            assert_eq!(case.go(&Script::default()), missing);
            assert_eq!(all(&case.new), case.before);
            assert_eq!(case.new.exists(), !case.before.is_empty());
        });
    }

    #[test]
    fn a_place_that_cannot_be_used_leaves_the_cache_where_it_is() {
        for other_drive in [false, true] {
            let case = case("folder-blocked", false, other_drive);
            // A folder cannot be made below a file.
            let new = case.t.file("drive/file", "mine").join("jaxe-cache");
            let end = move_to(&case.t, &Script::default(), &case.cache, &new);
            assert!(matches!(end, Err(Stop::Failed(_))));
            assert_eq!(
                (all(&case.cache), case.setting()),
                (case.now.clone(), String::new())
            );
            assert!(!record(&case.t).exists());
        }
    }

    #[test]
    fn a_move_to_a_drive_that_is_gone_waits_for_it() {
        let case = case("folder-unplugged", true, false);
        // To the last rename, before the setting.
        for moment in 1.. {
            Ends::at(moment, true, |ui| case.go(ui));
            if !case.cache.exists() {
                break;
            }
        }
        let (drive, away) = (case.t.dir().join("drive"), case.t.dir().join("away"));
        fs::rename(&drive, &away).unwrap();
        settle(&case.t, &Script::default()).unwrap();
        assert!(record(&case.t).exists());
        fs::rename(&away, &drive).unwrap();
        settle(&case.t, &Script::default()).unwrap();
        case.check_as_before();
    }

    /// A move that ended half way, and a file where a folder of the cache has to go back to.
    fn stuck(name: &str) -> (Case, PathBuf) {
        let case = case(name, false, false);
        let mut moment = 0;
        while case.cache.exists() {
            Ends::at(moment, true, |ui| case.go(ui));
            moment += 1;
        }
        let block = case.t.file("local/jaxe/cache/shaders", "in the way");
        assert_eq!(settle(&case.t, &Script::default()), Ok(false));
        assert!(case.cache.join("pipelines/created-pipelines.bin").exists());
        (case, block)
    }

    #[test]
    fn a_cache_that_cannot_all_go_back_yet_is_not_moved_again() {
        let (case, block) = stuck("folder-stuck");
        let stuck = text!("shaders.moveStuck", &case.cache.display());
        let end = pick(&case.t, &case.t.dir().join("drive"));
        assert_eq!(end, Err(stuck.into()));
        fs::remove_file(block).unwrap();
        assert_eq!(settle(&case.t, &Script::default()), Ok(true));
        case.check_as_before();
    }

    #[test]
    fn what_a_move_left_somewhere_does_not_come_back_after_fix_shaders() {
        let (case, _) = stuck("folder-reset");
        super::super::cache::reset(&case.t, &Script::default()).unwrap();
        initialize_cache(&case.t, &Script::default()).unwrap();
        let left = all(&case.cache);
        assert!(
            left.iter().all(|(name, _)| name.starts_with("pack-merged")),
            "{left:?}"
        );
    }

    #[test]
    fn a_second_launcher_keeps_its_hands_off_a_move_that_goes_on() {
        let case = case("folder-second", false, false);
        let lock = claim(&case.t, File::options().create(true)).unwrap();
        let busy = Err(Stop::from(text!("shaders.beingMoved")));
        assert_eq!(settle(&case.t, &Script::default()).map(drop), busy);
        assert_eq!(initialize_cache(&case.t, &Script::default()), busy);
        assert_eq!(case.go(&Script::default()), busy);
        drop(lock);
        settle(&case.t, &Script::default()).unwrap();
        case.check_as_before();
    }

    #[test]
    fn settings_that_cannot_be_read_decide_nothing() {
        let case = case("folder-unread", true, true);
        let mut moment = 0;
        while case.setting().is_empty() {
            let _ = settle(&case.t, &Script::default());
            Ends::at(moment, true, |ui| case.go(ui));
            moment += 1;
        }
        let ini = case.t.install.ini();
        let away = case.t.dir().join("away.ini");
        fs::rename(&ini, &away).unwrap();
        let there = all(&case.new);
        assert!(settle(&case.t, &Script::default()).is_err());
        assert_eq!(all(&case.new), there);
        fs::rename(&away, &ini).unwrap();
        settle(&case.t, &Script::default()).unwrap();
        case.check_moved();
    }

    fn pick(t: &Test, folder: &Path) -> Done {
        let ui = Script::default();
        ui.files.lock().unwrap().push(folder.to_owned());
        change(t, &ui)
    }

    #[cfg(unix)]
    #[test]
    fn another_name_of_the_cache_is_never_a_new_place() {
        use std::os::unix::fs::symlink;
        let case = case("folder-alias", false, false);
        let dir = case.t.dir();
        let refused = |text: Text| Err(Stop::from(text));
        let alias = dir.join("alias");
        for (to, end) in [
            (
                case.cache.join("shaders"),
                refused(text!("shaders.insideCache")),
            ),
            (case.cache.clone(), refused(text!("shaders.insideCache"))),
        ] {
            symlink(to, &alias).unwrap();
            assert_eq!(pick(&case.t, &alias), end);
            case.check_as_before();
            fs::remove_file(&alias).unwrap();
        }

        // The folder that is made there is a link itself, to the cache and to the saves.
        let new = dir.join("drive/jaxe-cache");
        symlink(&case.cache, &new).unwrap();
        assert_eq!(pick(&case.t, &dir.join("drive")), Ok(()));
        assert_eq!(
            (all(&case.cache), case.setting()),
            (case.now.clone(), String::new())
        );
        fs::remove_file(&new).unwrap();
        case.t.file("local/jaxe/data/save", "mine");
        symlink(dir.join("local/jaxe/data"), &new).unwrap();
        let linked = refused(text!("shaders.linked", &new.display()));
        assert_eq!(pick(&case.t, &dir.join("drive")), linked);
        assert_eq!(all(&dir.join("local/jaxe/data")).len(), 1);
        fs::remove_file(&new).unwrap();

        // The cache is behind a link: what the link leads to is not the launcher's to move.
        fs::rename(&case.cache, dir.join("elsewhere")).unwrap();
        symlink(dir.join("elsewhere"), &case.cache).unwrap();
        let linked = refused(text!("shaders.linked", &case.cache.display()));
        assert_eq!(pick(&case.t, &dir.join("drive")), linked);
        assert_eq!(
            (all(&dir.join("elsewhere")), new.exists()),
            (case.now.clone(), false)
        );
    }

    #[test]
    fn a_folder_among_the_saves_or_in_the_install_is_no_place_for_the_cache() {
        let case = case("folder-own", false, false);
        for folder in ["local/jaxe/data", "jaxe", "jaxe/bin"] {
            let folder = case.t.dir().join(folder);
            fs::create_dir_all(&folder).unwrap();
            let new = folder.join("jaxe-cache");
            let end = pick(&case.t, &folder);
            match folder.ends_with("jaxe") {
                // Beside `jaxe.ps1`, where nothing else has this name.
                true => assert_eq!(end, Ok(())),
                false => assert_eq!(end, Err(text!("shaders.notACache", &new.display()).into())),
            }
        }
    }
}
