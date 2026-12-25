//! The game folder: what is in it, picking another one, and opening it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde::Serialize;

use super::{not_saved, settings, told};
use crate::actions::{Reply, reply};
use crate::ctx::Ctx;
use crate::text;
use crate::text::Text;
use crate::ui::{Done, Kind, Pick, Picked, Stop, Ui};
use crate::{job, open, saves, title};

/// `gameFolder`, as `Update-Folder` shows it.
#[derive(Debug, Serialize)]
struct Folder {
    /// `none`: no folder is saved and none was found beside the install. `missing`: the game cannot be read in it.
    state: &'static str,
    path: String,
    exe: String,
    id: String,
}

pub fn tell(ctx: &Ctx) {
    ctx.fact("gameFolder", &read(ctx));
}

fn read(ctx: &Ctx) -> Folder {
    let settings = ctx.settings();
    let saved = settings.get("GameDir");
    if let Some((dir, title)) = title::current(&ctx.install, &settings) {
        return Folder {
            state: "ok",
            path: dir.display().to_string(),
            exe: title.exe,
            id: title.id,
        };
    }
    Folder {
        state: if saved.is_empty() { "none" } else { "missing" },
        path: saved.to_owned(),
        exe: String::new(),
        id: String::new(),
    }
}

/// The saved folder, or the one found beside the install.
fn dir(ctx: &Ctx) -> Option<PathBuf> {
    let path = read(ctx).path;
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// `Invoke-BrowseGame`. A folder without the game is saved too; the page then says what is wrong with it.
pub fn browse(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done<Option<Text>> {
    let start = dir(ctx).filter(|dir| dir.is_dir());
    let pick = Pick {
        what: Picked::Folder,
        title: Some(text!("ui.pickGame")),
        start: start.or_else(|| ctx.install.root.parent().map(Path::to_owned)),
        ..Pick::default()
    };
    let picked = ui.pick(pick).ok_or(Stop::Cancelled)?;
    // jaxe.ini holds text. A name that is none would come back as another folder.
    let path = picked.to_str().ok_or_else(|| text!("app.saveRefused"))?;
    ctx.change(&[("GameDir", path)])
        .map_err(|error| not_saved(&error))?;
    if let Some(title) = title::read(&picked) {
        saves::initialize_title(ctx, &title.id)?;
    }
    Ok(None)
}

/// Brings the data an older version kept in the install to the shared folder, when the launcher opens (`Set-Title` in
/// `Load-Settings`). A job, so that nothing plays or copies saves meanwhile.
pub fn adopt(ctx: &Arc<Ctx>) {
    let Some((_, title)) = settings(ctx)
        .ok()
        .and_then(|settings| title::current(&ctx.install, &settings))
    else {
        return;
    };
    if title.id.is_empty() || !ctx.install.root.join("data").join(&title.id).is_dir() {
        return;
    }
    let ctx = ctx.clone();
    thread::spawn(move || {
        while !ctx.jobs.closing() {
            let id = title.id.clone();
            let work = move |ctx: &Arc<Ctx>, _: &dyn Ui| {
                saves::initialize_title(ctx, &id)?;
                Ok(None)
            };
            if job::start(&ctx, "play.adopt", work).is_ok() {
                return;
            }
            // Another area began with a job of its own.
            thread::sleep(Duration::from_millis(200));
        }
    });
}

/// *Open Game Folder*.
pub fn open_game(ctx: &Ctx) -> Reply {
    match dir(ctx).filter(|dir| dir.is_dir()) {
        Some(dir) => show(&dir),
        None => told(Kind::Warning, text!("play.pickFirst")),
    }
}

/// *Open Saves/Data*: the title's folder in the active save profile. A job, for it first brings over what an older
/// version kept in the install (`Set-Title`).
pub fn open_saves(ctx: &Arc<Ctx>, ui: &dyn Ui) -> Done<Option<Text>> {
    let title = title::current(&ctx.install, &settings(ctx)?).map(|(_, title)| title);
    let Some(title) = title.filter(|title| !title.id.is_empty()) else {
        ui.say(Kind::Warning, vec![text!("play.pickFirst")]);
        return Ok(None);
    };
    saves::initialize_title(ctx, &title.id)?;
    let dir = saves::data_root(ctx).join(&title.id);
    if !dir.is_dir() {
        ui.say(Kind::Info, vec![text!("play.noData", &dir.display())]);
    } else if open::folder(&dir).is_err() {
        ui.say(Kind::Warning, vec![text!("app.openFailed")]);
    }
    Ok(None)
}

fn show(dir: &Path) -> Reply {
    match open::folder(dir) {
        Ok(()) => reply(()),
        Err(_) => told(Kind::Warning, text!("app.openFailed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Test};
    use crate::ui::Question;
    use std::sync::Mutex;

    const CONFIG: &str =
        r#"<Game><Identity/><TitleId>4a3b</TitleId><Executable Name="Game.exe"/></Game>"#;

    /// Picks this folder when asked, and keeps what it is told.
    #[derive(Default)]
    struct Player {
        picks: Option<PathBuf>,
        told: Mutex<Vec<Question>>,
    }

    impl Player {
        fn picking(picks: Option<PathBuf>) -> Self {
            Self {
                picks,
                ..Self::default()
            }
        }

        fn told(&self) -> Question {
            self.told.lock().unwrap().pop().expect("a message")
        }
    }

    impl Ui for Player {
        fn step(&self, _: Text, _: Option<f64>) {}
        fn ask(&self, question: Question) -> Option<usize> {
            self.told.lock().unwrap().push(question);
            None
        }
        fn toast(&self, _: &'static str, _: Text) {}
        fn pick(&self, pick: Pick) -> Option<PathBuf> {
            assert_eq!(pick.what, Picked::Folder);
            assert!(pick.start.unwrap().is_dir());
            self.picks.clone()
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn state(test: &Test) -> (&'static str, String) {
        let folder = read(test);
        (folder.state, folder.path)
    }

    #[test]
    fn the_page_goes_from_no_folder_to_one_that_is_ready() {
        let test = testing::ctx("play-folder");
        assert_eq!(state(&test), ("none", String::new()));
        // A folder without the game is kept, with a warning.
        let empty = test.dir().join("empty");
        std::fs::create_dir(&empty).unwrap();
        browse(&test.ctx, &Player::picking(Some(empty.clone()))).unwrap();
        assert_eq!(state(&test), ("missing", empty.display().to_string()));
        let config = test.file("game/MicrosoftGame.Config", CONFIG);
        let game = config.parent().unwrap();
        browse(&test.ctx, &Player::picking(Some(game.to_owned()))).unwrap();
        let folder = read(&test);
        assert_eq!(
            (folder.state, &*folder.exe, &*folder.id),
            ("ok", "Game.exe", "4A3B")
        );
        // The drive is gone.
        std::fs::remove_dir_all(game).unwrap();
        assert_eq!(state(&test), ("missing", game.display().to_string()));
    }

    #[test]
    fn closing_the_picker_changes_nothing() {
        let test = testing::ctx("play-pick-none");
        let before = std::fs::read(test.install.ini()).unwrap();
        assert_eq!(browse(&test.ctx, &Player::default()), Err(Stop::Cancelled));
        assert_eq!(std::fs::read(test.install.ini()).unwrap(), before);
    }

    #[test]
    fn a_folder_that_cannot_be_saved_is_a_failure() {
        let test = testing::ctx("play-pick-full");
        std::fs::remove_file(test.install.ini()).unwrap();
        let picked = Player::picking(Some(test.dir().to_owned()));
        let stop = browse(&test.ctx, &picked).unwrap_err();
        assert_eq!(stop, Stop::Failed(vec![text!("app.missing")]));
    }

    #[test]
    fn saves_are_only_opened_once_there_are_some() {
        let test = testing::ctx("play-saves");
        assert_eq!(open_game(&test).unwrap()["kind"], "warning");
        let player = Player::default();
        open_saves(&test.ctx, &player).unwrap();
        let told = player.told();
        assert_eq!(
            (told.kind, told.lines),
            (Kind::Warning, vec![text!("play.pickFirst")])
        );
        test.file("MicrosoftGame.Config", CONFIG);
        open_saves(&test.ctx, &player).unwrap();
        let told = player.told();
        let dir = saves::data_root(&test).join("4A3B");
        assert_eq!(
            (told.kind, told.lines),
            (Kind::Info, vec![text!("play.noData", &dir.display())])
        );
    }

    #[cfg(unix)]
    #[test]
    fn no_other_games_saves_are_opened_while_the_settings_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let test = testing::ctx("play-saves-unread");
        // The game beside the install, which is only taken when no other folder is saved.
        test.file("MicrosoftGame.Config", CONFIG);
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(test.install.ini(), mode).unwrap();
        };
        allow(0o0);
        let stopped = open_saves(&test.ctx, &Player::default());
        allow(0o644);
        assert_eq!(stopped, Err(Stop::Failed(vec![text!("app.unreadable")])));
    }
}
