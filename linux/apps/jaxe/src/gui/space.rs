//! The Tools page's old logs card: what the logs of earlier runs take, and the dialog that shows the
//! exact commands before anything is removed.

use std::path::PathBuf;

use super::view::{bytes, s};
use super::{App, post};
use crate::space::{self, Cleanup, Confirmed};

#[derive(Default)]
pub(super) struct Space {
    logs: Option<Cleanup>,
    /// The cleanup the dialog shows: Remove runs exactly this one.
    shown: Option<Cleanup>,
    /// Counts measurements, so an older one that finishes late is dropped.
    measured: u64,
}

fn size(count: u64) -> String {
    if count >= 1 << 30 {
        format!("{:.1} GB", count as f64 / (1u64 << 30) as f64)
    } else {
        bytes(count)
    }
}

fn files(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

impl App {
    pub(super) fn logs_folder(&self) -> Option<PathBuf> {
        self.state
            .borrow()
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.loaded.as_ref().ok())
            .map(|loaded| loaded.resolved.settings.paths.logs.to_path_buf())
    }

    /// Looks again at what old run logs take. Nothing is removed.
    pub(super) fn measure_space(&self) {
        let Some(folder) = self.logs_folder() else { return };
        let id = {
            let mut state = self.state.borrow_mut();
            state.space.measured += 1;
            state.space.measured
        };
        let app = self.app();
        app.set_space_measuring(true);
        app.set_space_error(s(""));
        std::thread::spawn(move || {
            let logs = space::logs(&folder);
            post(move |app| {
                if app.state.borrow().space.measured == id {
                    app.show_space(logs);
                }
            });
        });
    }

    pub(super) fn show_space(&self, logs: anyhow::Result<Option<Cleanup>>) {
        let ui = self.app();
        ui.set_space_error(s(logs.as_ref().err().map_or_else(String::new, |error| format!("{error:#}"))));
        let logs = logs.ok().flatten();
        ui.set_space_logs(s(logs.as_ref().map_or_else(String::new, |found| size(found.bytes))));
        ui.set_space_measuring(false);
        self.state.borrow_mut().space.logs = logs;
    }

    fn show_cleanup(&self, cleanup: Cleanup) {
        let ui = self.app();
        ui.set_cleanup_title(s("Remove old run logs?"));
        ui.set_cleanup_detail(s(format!(
            "Frees {} in {}: {}, logs of every run but the newest. Nothing outside it is touched.",
            size(cleanup.bytes),
            cleanup.folder().display(),
            files(cleanup.files),
        )));
        ui.set_cleanup_commands(s(cleanup.shown()));
        ui.set_cleanup_error(s(""));
        ui.set_cleanup_open(true);
        self.state.borrow_mut().space.shown = Some(cleanup);
    }

    pub(super) fn review_cleanup(&self) {
        if !self.app().get_free() {
            return;
        }
        let cleanup = self.state.borrow().space.logs.clone();
        if let Some(cleanup) = cleanup {
            self.show_cleanup(cleanup);
        }
    }

    pub(super) fn cancel_cleanup(&self) {
        if self.app().get_cleaning() {
            return;
        }
        self.state.borrow_mut().space.shown = None;
        self.app().set_cleanup_open(false);
    }

    /// Runs the cleanup the dialog shows, once it is still what it shows.
    pub(super) fn confirm_cleanup(&self) {
        let ui = self.app();
        if ui.get_cleaning() || self.state.borrow().activity != super::Activity::Idle {
            return;
        }
        let Some(approved) = self.state.borrow().space.shown.clone() else {
            return;
        };
        ui.set_cleaning(true);
        ui.set_cleanup_error(s(""));
        std::thread::spawn(move || {
            let confirmed = space::confirm(&approved);
            post(move |app| {
                let ui = app.app();
                ui.set_cleaning(false);
                match confirmed {
                    Ok(Confirmed::Freed {
                        bytes,
                        files: count,
                    }) => {
                        app.state.borrow_mut().space.shown = None;
                        ui.set_cleanup_open(false);
                        app.success(format!("Removed {}, {} freed", files(count), size(bytes)));
                        app.measure_space();
                    }
                    Ok(Confirmed::Changed(Some(now))) => {
                        app.show_cleanup(now);
                        ui.set_cleanup_error(s(
                            "What Remove would remove changed. Check the commands again.",
                        ));
                    }
                    Ok(Confirmed::Changed(None)) => {
                        app.state.borrow_mut().space.shown = None;
                        ui.set_cleanup_open(false);
                        app.measure_space();
                    }
                    Err(error) => {
                        ui.set_cleanup_error(s(format!("{error:#}")));
                        app.measure_space();
                    }
                }
            });
        });
    }
}
