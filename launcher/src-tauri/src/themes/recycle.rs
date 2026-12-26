//! One file to the Recycle Bin: `DeleteFile` with `SendToRecycleBin`.

use std::path::Path;

use crate::text;
use crate::ui::Done;
#[cfg(windows)]
use crate::ui::Stop;

/// Only ever a plain file: Windows would take a whole folder as well.
pub fn recycle(file: &Path) -> Done {
    if !std::fs::symlink_metadata(file)?.is_file() {
        return Err(text!("themes.noFile").into());
    }
    delete(file)
}

/// Windows asks before it deletes for good what the Recycle Bin cannot take.
#[cfg(windows)]
fn delete(file: &Path) -> Done {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    // A list with one path: a zero ends it, another one the list. Relative paths and signs like `*` would be more than
    // one file; the path is whole and its name came from the folder itself, where Windows allows no such signs.
    let mut list: Vec<u16> = std::path::absolute(file)?
        .as_os_str()
        .encode_wide()
        .collect();
    list.extend([0, 0]);
    // SAFETY: the structure is plain data for which zero is a value, and the list outlives the call.
    let (code, aborted) = unsafe {
        let mut work: SHFILEOPSTRUCTW = std::mem::zeroed();
        work.wFunc = FO_DELETE;
        work.pFrom = list.as_ptr();
        work.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING) as u16;
        let code = SHFileOperationW(&mut work);
        (code, work.fAnyOperationsAborted != 0)
    };
    match code {
        _ if aborted => Err(Stop::Cancelled),
        0 if std::fs::symlink_metadata(file).is_err() => Ok(()),
        _ => Err(text!("themes.notRecycled").into()),
    }
}

/// There is no Recycle Bin of Windows here: the file is renamed, so nothing is lost while testing.
#[cfg(not(windows))]
fn delete(file: &Path) -> Done {
    Ok(std::fs::rename(file, file.with_extension("recycled"))?)
}
