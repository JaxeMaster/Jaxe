//! The Changelog page: what this launcher adds, the release notes, and a newer release when one is out.

use std::os::unix::process::CommandExt;

use jaxe_gui::{NoteKind, NoteLine};

use super::view::{model, s};
use super::{Activity, App, post};
use crate::release::{self, Kind, Release};

#[derive(Default)]
pub(super) enum Check {
    #[default]
    Idle,
    Checking,
    Done(Vec<Release>),
    Failed(String),
}

fn lines(notes: &str) -> impl Iterator<Item = NoteLine> {
    release::lines(notes).into_iter().map(|(kind, text)| NoteLine {
        kind: match kind {
            Kind::Heading => NoteKind::Heading,
            Kind::Bullet => NoteKind::Bullet,
            Kind::Text => NoteKind::Text,
        },
        text: s(text),
    })
}

fn title(version: &str, date: &str) -> NoteLine {
    let date = if date.is_empty() { String::new() } else { format!("  ·  {date}") };
    NoteLine { kind: NoteKind::Title, text: s(format!("Jaxe for Linux v{version}{date}")) }
}

impl App {
    /// The published notes, or this version's own from its folder until they are here.
    pub(super) fn fill_updates(&self) {
        let app = self.app();
        let state = self.state.borrow();
        let installed = release::version();
        let published = match &state.check {
            Check::Done(releases) => releases.as_slice(),
            _ => &[],
        };
        let offer = installed.as_deref().and_then(|installed| release::newer(published, installed));
        let mut notes: Vec<NoteLine> = published
            .iter()
            .flat_map(|release| std::iter::once(title(&release.version, &release.date)).chain(lines(&release.notes)))
            .collect();
        if notes.is_empty() && let (Some(version), Some(own)) = (&installed, release::notes()) {
            notes = std::iter::once(title(version, "")).chain(lines(&own)).collect();
        }
        app.set_version(s(installed.as_deref().unwrap_or_default()));
        app.set_notify_updates(state.preferences.notify_updates());
        app.set_update_offer(s(offer.map_or("", |release| release.version.as_str())));
        app.set_checking(matches!(state.check, Check::Checking));
        app.set_checked(matches!(state.check, Check::Done(_)));
        app.set_check_error(s(match &state.check {
            Check::Failed(why) => why.as_str(),
            _ => "",
        }));
        app.set_mod_notes(model(lines(include_str!("../../launcher-mods.md")).collect()));
        app.set_release_notes(model(notes));
    }

    /// Reads the releases from GitHub, off the UI thread.
    pub(super) fn check_updates(&self) {
        if matches!(self.state.borrow().check, Check::Checking) {
            return;
        }
        self.state.borrow_mut().check = Check::Checking;
        self.fill_updates();
        std::thread::spawn(|| {
            let found = release::published();
            post(move |app| {
                app.state.borrow_mut().check = found.map_or_else(Check::Failed, Check::Done);
                app.fill_updates();
            });
        });
    }

    /// Puts the newer release in this one's place, off the UI thread, then goes on as that one.
    pub(super) fn install_update(&self) {
        let app = self.app();
        let version = app.get_update_offer().to_string();
        if version.is_empty() || app.get_updating() || !app.get_free() {
            return;
        }
        app.set_updating(true);
        app.set_update_error(s(""));
        std::thread::spawn(move || {
            let installed = release::install(&version);
            post(move |app| {
                app.app().set_updating(false);
                let left = match installed {
                    // A game started meanwhile keeps this launcher as its own until it ends.
                    Ok(_) if app.state.borrow().activity != Activity::Idle => format!("Version {version} is in place and opens with the next start."),
                    Ok(program) => {
                        let error = std::process::Command::new(program).args(std::env::args_os().skip(1)).exec();
                        format!("Version {version} is in place. Start Jaxe again to use it: {error}")
                    }
                    Err(why) => format!("Version {version} could not be installed: {why}"),
                };
                app.app().set_update_error(s(left));
            });
        });
    }
}
