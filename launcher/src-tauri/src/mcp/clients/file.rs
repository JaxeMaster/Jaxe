//! Reading and replacing a file that a running assistant may change at any moment.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use super::Broken;
use crate::files::{is_busy, patiently, write_new, write_then};
use crate::ui::{Done, Stop, Ui};

const MARK: &[u8] = b"\xEF\xBB\xBF";
/// When Claude Code takes a lock for left behind.
const LEFT: Duration = Duration::from_secs(10);
const PATIENCE: Duration = Duration::from_secs(12);

/// `None` when there is no file.
pub fn read(file: &Path) -> io::Result<Option<Vec<u8>>> {
    match patiently(|| fs::read(file)) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The byte-order mark, if any, and the text after it.
pub fn text(bytes: Option<&[u8]>) -> Result<(&[u8], &str), Broken> {
    let bytes = bytes.unwrap_or_default();
    let (mark, rest) = bytes.split_at(if bytes.starts_with(MARK) {
        MARK.len()
    } else {
        0
    });
    Ok((mark, str::from_utf8(rest).map_err(|_| Broken)?))
}

/// Puts a new file in the place of the old one, all at once. `AlreadyExists` when it is no longer what it was `before`:
/// somebody else's change must go in first.
pub fn replace(file: &Path, before: Option<&[u8]>, after: &[u8]) -> io::Result<()> {
    let Some(before) = before else {
        return write_new(file, after);
    };
    write_then(file, after, |temp| {
        // Claude Code's file is for its owner alone.
        fs::set_permissions(temp, fs::metadata(file)?.permissions())?;
        patiently(|| {
            if fs::read(file)? != before {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(temp, file)
        })
    })
}

/// Claude Code's own lock on its file: a folder beside it, also beside a link. While it is there, no other Claude Code
/// writes the file, so none can undo the change with what it read before.
pub struct Lock(PathBuf);

impl Lock {
    pub fn take(file: &Path, ui: &dyn Ui, busy: impl Fn() -> Stop) -> Done<Self> {
        let mut path = file.as_os_str().to_owned();
        path.push(".lock");
        let path = PathBuf::from(path);
        let start = Instant::now();
        loop {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let made = fs::metadata(&path).and_then(|meta| meta.modified());
                    if made.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > LEFT)) {
                        let _ = fs::remove_dir(&path);
                    }
                }
                // Windows is still taking the last one away.
                Err(e) if is_busy(&e) => {}
                Err(e) => return Err(e.into()),
            }
            if start.elapsed() > PATIENCE {
                return Err(busy());
            }
            ui.check()?;
            sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}
