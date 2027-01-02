//! One launcher at a time changes the add-ons: two may be open for one install, and a start can meet an update.

use std::fs::{self, File, TryLockError};
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use super::base::Base;
use crate::text;
use crate::ui::{Done, Ui};

/// Held from the first look at an add-on's folders until its files are all in place, never during a download. It ends
/// with the launcher, however that ends. The PowerShell launcher knows no turns, so the names of folders in work are
/// ones that no other launcher uses, too.
pub struct Turn {
    _file: Option<File>,
}

impl Turn {
    /// `None` while another launcher has it. Not to be taken twice: the second one would wait for the first.
    pub fn take(base: &Base) -> Option<Self> {
        let folder = base.root.join("addons");
        let open = || -> io::Result<File> {
            fs::create_dir_all(&folder)?;
            let mut options = File::options();
            options.read(true).write(true).create(true).truncate(false);
            options.open(folder.join(".lock"))
        };
        let file = open().ok();
        let is_busy = file
            .as_ref()
            .is_some_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)));
        // On a drive that has no locks it goes on without one, as the PowerShell launcher always does.
        (!is_busy).then_some(Self { _file: file })
    }

    pub fn wait(base: &Base, ui: &dyn Ui) -> Done<Self> {
        let end = Instant::now() + base.patience;
        loop {
            if let Some(turn) = Self::take(base) {
                return Ok(turn);
            }
            ui.check()?;
            if Instant::now() >= end {
                return Err(text!("addons.otherLauncher").into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
