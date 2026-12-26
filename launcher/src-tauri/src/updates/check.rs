//! `Check-Update`: whether there is a newer release, and what the player wants to do about it.

use std::io;

use super::releases::{self, Release, Version};
use crate::text;
use crate::text::{Arg, Text};
use crate::ui::{Done, Kind, Question, Ui};

fn ask(ui: &dyn Ui, kind: Kind, lines: Vec<Text>, cancel: bool) -> Option<usize> {
    let mut buttons = vec![text!("ui.btn.Yes"), text!("ui.btn.No")];
    if cancel {
        buttons.push(text!("ui.btn.Cancel"));
    }
    ui.ask(Question {
        kind,
        lines,
        buttons,
    })
}

/// `latest`: what the servers said. `have`: the installed version. Whether the game should start now, which only counts
/// for `before_play`.
pub fn decide(
    have: &str,
    ui: &dyn Ui,
    before_play: bool,
    latest: io::Result<Release>,
    install: impl FnOnce(&Release) -> Done,
) -> Done<bool> {
    let release = latest.as_ref().ok();
    let package = release.and_then(|release| release.package(false));
    let new = package.and_then(|package| Version::parse(package.number));
    let (Some(release), Some(package), Some(new)) = (release, package, new) else {
        let why = match &latest {
            Err(error) => text!("updates.checkFailed", releases::why(error)),
            Ok(_) => text!("release.noMatch"),
        };
        if before_play {
            let lines = vec![why, text!("updates.playAnyway")];
            return Ok(ask(ui, Kind::Warning, lines, false) == Some(0));
        }
        ui.say(Kind::Warning, vec![why]);
        return Ok(false);
    };

    let number = package.number;
    let mine = Version::parse(have);
    if mine.as_ref().is_none_or(|mine| new > *mine) {
        let version = match have {
            "" => text!("updates.unknownVersion").into(),
            _ => Arg::from(have),
        };
        let question = text!("updates.newVersion", number, version);
        let mut lines = vec![question, text!("updates.stays")];
        if before_play {
            lines.push(text!("updates.playChoice"));
        }
        let answer = ask(ui, Kind::Question, lines, before_play);
        if answer == Some(0) {
            install(release)?;
        }
        return Ok(answer == Some(1));
    }
    if !before_play {
        // The backup server can be releases behind, so an older version there says nothing about the newest one.
        match mine.is_some_and(|mine| new < mine) && package.asset.is_from_backup() {
            true => ui.say(
                Kind::Warning,
                vec![text!("updates.onlyBackup", number, have)],
            ),
            false => ui.say(Kind::Info, vec![text!("updates.latest", have)]),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Script, Stop};

    fn release(number: &str, server: &str) -> Release {
        let url = format!("https://{server}/releases/download/v{number}/jaxe-v{number}.zip");
        let asset = serde_json::json!({ "name": format!("jaxe-v{number}.zip"), "browser_download_url": url });
        let release = serde_json::json!({ "tag_name": format!("v{number}"), "assets": [asset] });
        serde_json::from_value(release).unwrap()
    }

    #[test]
    fn giving_the_update_up_or_a_failed_one_does_not_start_the_game() {
        let github = || Ok(release("2.0.0", "github.com/JaxeMaster/Jaxe"));
        for stop in [Stop::Cancelled, text!("updates.failed").into()] {
            let ui = Script::answering(&[Some(0)]);
            let install = |_: &Release| Err(stop.clone());
            assert_eq!(
                decide("1.0.0", &ui, true, github(), install),
                Err(stop.clone())
            );
        }
        // The question was closed, by Esc or because the launcher closes.
        for before_play in [true, false] {
            let ui = Script::answering(&[None]);
            let result = decide("1.0.0", &ui, before_play, github(), |_| {
                panic!("not asked for")
            });
            assert_eq!(result, Ok(false));
        }
    }

    #[test]
    fn a_server_that_does_not_answer_stops_the_game_only_when_the_player_says_so() {
        for (answer, play) in [(Some(0), true), (Some(1), false), (None, false)] {
            let ui = Script::answering(&[answer]);
            let offline = Err(io::Error::other("no connection"));
            let result = decide("1.0.0", &ui, true, offline, |_| {
                panic!("nothing to install")
            });
            assert_eq!(result, Ok(play));
            assert_eq!(
                ui.told(),
                ["Could not check for updates: no connection\nPlay the installed version anyway?"]
            );
        }
    }
}
