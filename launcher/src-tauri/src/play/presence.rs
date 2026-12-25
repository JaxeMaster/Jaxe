//! What Discord shows: `Sync-DiscordPresence`. `discord.rs` brings it there.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{Value, json};

use super::discord::Discord;
use super::profiles;
use crate::ctx::Ctx;
use crate::title;

/// `$DiscordAssetKey`: the picture's name on the Discord application's page.
const PICTURE: &str = "jaxe";
/// Discord's limit for each line, in UTF-16 units.
const LONGEST: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Playing,
    Crashed,
}

/// The state and since when it is that one, in seconds since 1970. Discord counts up from there.
#[derive(Default)]
struct Now(Option<(State, i64)>);

impl Now {
    /// `opened`: when the launcher started. A game's state begins with the game.
    fn follow(&mut self, game: Game, now: i64, opened: i64) -> (State, i64) {
        let next = match self.0 {
            Some((State::Playing, since)) if game.running => {
                (State::Playing, game.since.unwrap_or(since))
            }
            _ if game.running => (State::Playing, game.since.unwrap_or(now)),
            Some(same @ (State::Waiting | State::Crashed, _)) => same,
            Some((State::Playing, _)) => (State::Waiting, now),
            None => (State::Waiting, opened),
        };
        self.0 = Some(next);
        next
    }
}

#[derive(Default)]
pub struct Presence {
    now: Mutex<Now>,
    discord: Discord,
}

#[cfg(test)]
impl Presence {
    pub fn wanted(&self) -> Option<Value> {
        self.discord.wanted()
    }
}

/// The `game` fact of the start area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Game {
    pub running: bool,
    /// In seconds since 1970.
    since: Option<i64>,
}

pub fn game(ctx: &Ctx) -> Game {
    let facts = ctx.facts();
    let game = facts.get("game");
    let known = |name: &str| game.and_then(|game| game.get(name));
    let running = known("running").and_then(Value::as_bool);
    Game {
        running: running.unwrap_or_else(|| ctx.game.running()),
        since: known("since").and_then(Value::as_i64).map(|ms| ms / 1000),
    }
}

/// The crash check found that the last game crashed. Discord says so until the next one starts.
pub fn crashed(ctx: &Arc<Ctx>) {
    lock(&ctx.play.presence.now).0 = Some((State::Crashed, seconds(SystemTime::now())));
    ctx.touch();
}

#[cfg(test)]
pub fn is_crashed(ctx: &Ctx) -> bool {
    matches!(lock(&ctx.play.presence.now).0, Some((State::Crashed, _)))
}

fn lock(now: &Mutex<Now>) -> std::sync::MutexGuard<'_, Now> {
    now.lock().unwrap_or_else(PoisonError::into_inner)
}

fn seconds(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since.as_secs().try_into().unwrap_or_default()
}

pub fn sync(ctx: &Ctx) {
    // It is on by default: a file that cannot be read must not show what the player had switched off.
    let Ok(settings) = super::settings(ctx) else {
        return;
    };
    let Presence { now, discord } = &ctx.play.presence;
    if !settings.on("DiscordPresence") {
        return discord.show(None);
    }
    let (state, since) = {
        static OPENED: OnceLock<i64> = OnceLock::new();
        let time = seconds(SystemTime::now());
        let opened = *OPENED.get_or_init(|| time);
        lock(now).follow(game(ctx), time, opened)
    };
    let name = title::current(&ctx.install, &settings)
        .filter(|_| state != State::Waiting)
        .map_or_else(String::new, |(dir, _)| display_name(&dir));
    let tier = profiles::tier(&ctx.machine.for_rules(&settings), &settings);
    discord.show(Some(activity(
        state,
        since,
        &name,
        tier,
        &ctx.install.version(),
    )));
}

/// `Get-TitleDisplayName`: empty when the folder does not say it.
pub fn display_name(dir: &Path) -> String {
    static NAME: OnceLock<Regex> = OnceLock::new();
    let name = NAME.get_or_init(|| {
        Regex::new(r"<DisplayName>\s*([^<]+?)\s*</DisplayName>").expect("a valid pattern")
    });
    let text = fs::read(dir.join("MicrosoftGame.Config")).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let found = name.captures(&text);
    found.map_or_else(String::new, |found| decode(&found[1]))
}

/// The entities XML has, which is all a name in this file can be written with.
fn decode(text: &str) -> String {
    static ENTITY: OnceLock<Regex> = OnceLock::new();
    let entity = ENTITY.get_or_init(|| {
        Regex::new(r"&(?:#([0-9]{1,7})|#[xX]([0-9a-fA-F]{1,6})|(amp|lt|gt|quot|apos));")
            .expect("a valid pattern")
    });
    let one = |found: &regex::Captures| {
        let code = |i: usize, radix: u32| {
            let code = found.get(i)?.as_str();
            char::from_u32(u32::from_str_radix(code, radix).ok()?).map(String::from)
        };
        let named = found.get(3).map(|name| match name.as_str() {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            _ => "'",
        });
        code(1, 10)
            .or_else(|| code(2, 16))
            .or_else(|| named.map(str::to_owned))
            .unwrap_or_else(|| found[0].to_owned())
    };
    entity.replace_all(text, one).into_owned()
}

/// The activity as Discord takes it. The words are English for everyone, as in `jaxe.ps1`.
pub fn activity(state: State, since: i64, name: &str, tier: &str, version: &str) -> Value {
    let (label, details) = match (state, name) {
        (State::Waiting, _) => ("Waiting", "In the launcher".to_owned()),
        (State::Playing, "") => ("Playing", "In game".to_owned()),
        (State::Playing, name) => ("Playing", name.to_owned()),
        (State::Crashed, "") => ("Crashed", "Game crashed".to_owned()),
        (State::Crashed, name) => ("Crashed", format!("{name} crashed")),
    };
    let mut activity = json!({
        "details": short(details),
        "state": format!("{label}  \u{b7}  Profile: {tier}"),
        "assets": { "large_image": PICTURE, "large_text": format!("jaxe+ {version}") },
    });
    if since > 0 {
        activity["timestamps"] = json!({ "start": since });
    }
    activity
}

fn short(text: String) -> String {
    if text.encode_utf16().count() <= LONGEST {
        return text;
    }
    let mut room = LONGEST - 1;
    let fits = |c: &char| {
        let fits = c.len_utf16() <= room;
        room = room.saturating_sub(c.len_utf16());
        fits
    };
    let mut start: String = text.chars().take_while(fits).collect();
    start.push('\u{2026}');
    start
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;

    #[test]
    fn the_state_follows_the_game() {
        let mut now = Now::default();
        let off = Game::default();
        let on = |since| Game {
            running: true,
            since,
        };
        assert_eq!(now.follow(off, 100, 90), (State::Waiting, 90));
        assert_eq!(now.follow(off, 110, 90), (State::Waiting, 90));
        // Only seen to run at first; its start is known a moment later.
        assert_eq!(now.follow(on(None), 120, 90), (State::Playing, 120));
        assert_eq!(now.follow(on(None), 130, 90), (State::Playing, 120));
        assert_eq!(now.follow(on(Some(118)), 140, 90), (State::Playing, 118));
        assert_eq!(now.follow(off, 150, 90), (State::Waiting, 150));
        // A crash stays until the next game.
        now.0 = Some((State::Crashed, 151));
        assert_eq!(now.follow(off, 160, 90), (State::Crashed, 151));
        assert_eq!(now.follow(on(Some(170)), 171, 90), (State::Playing, 170));
    }

    #[test]
    fn a_game_the_start_area_reports_counts_from_its_start() {
        let test = testing::ctx("play-presence");
        assert_eq!(game(&test), Game::default());
        test.fact(
            "game",
            &json!({ "running": true, "since": 1_798_000_000_123_i64 }),
        );
        let known = Game {
            running: true,
            since: Some(1_798_000_000),
        };
        assert_eq!(game(&test), known);
        test.fact("game", &json!({ "running": false, "since": null }));
        assert_eq!(game(&test), Game::default());
    }

    #[test]
    fn nothing_is_shown_while_the_setting_is_off() {
        let test = testing::ctx("play-presence-off");
        let wanted = || {
            sync(&test);
            let activity = test.play.presence.wanted();
            activity.map(|activity| activity["details"].as_str().unwrap().to_owned())
        };
        assert!(test.settings().on("DiscordPresence"));
        assert_eq!(wanted().as_deref(), Some("In the launcher"));
        test.change(&[("DiscordPresence", "Off")]).unwrap();
        assert_eq!(wanted(), None);
        // Not even while the file cannot be read, though the default is On.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let allow = |mode| {
                fs::set_permissions(test.install.ini(), fs::Permissions::from_mode(mode)).unwrap();
            };
            allow(0o0);
            let unread = wanted();
            allow(0o644);
            assert_eq!(unread, None);
        }
        test.change(&[("DiscordPresence", "On")]).unwrap();
        assert_eq!(wanted().as_deref(), Some("In the launcher"));
    }

    #[test]
    fn a_name_is_read_with_its_entities_and_unknown_ones_stay() {
        assert_eq!(
            decode("A &#x26;amp; B &apos;C&apos; &copy; &#xD800; &#0065;"),
            "A &amp; B 'C' &copy; &#xD800; A"
        );
    }

    #[test]
    fn a_long_name_is_cut_between_characters() {
        let name = "\u{1f600}".repeat(80);
        let cut = short(name);
        assert_eq!(cut.encode_utf16().count(), 127);
        assert!(cut.ends_with("\u{1f600}\u{2026}"));
        assert_eq!(short("a".repeat(128)), "a".repeat(128));
    }
}
