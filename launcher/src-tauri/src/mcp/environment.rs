//! The environment of a server. A client passes on only the variables it knows of: neither Codex nor the protocol's own
//! library has `COMPUTERNAME` among them, by which the redaction finds the name of this PC. A game that is started here
//! would miss the others too.

/// Adds what a program started from the desktop has and this one did not get.
#[cfg(windows)]
pub fn complete() {
    for (name, value) in entries(&system::own()) {
        if std::env::var_os(&name).is_none() {
            // SAFETY: always sound on Windows, which locks the environment itself.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

#[cfg(not(windows))]
pub fn complete() {}

/// The variables in a block: `NAME=value`, each with a zero after it. A name can begin with `=`, such as `=C:` for the
/// folder on a drive, and those belong to a single program.
#[cfg(any(windows, test))]
fn entries(block: &[u16]) -> Vec<(String, String)> {
    let all = block.split(|unit| *unit == 0).filter_map(|entry| {
        let entry = String::from_utf16(entry).ok()?;
        let (name, value) = entry.split_once('=')?;
        (!name.is_empty()).then(|| (name.to_owned(), value.to_owned()))
    });
    all.collect()
}

#[cfg(windows)]
mod system {
    use std::{ptr, slice};

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows_sys::Win32::System::Environment::{
        CreateEnvironmentBlock, DestroyEnvironmentBlock,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// The user's variables and those of the PC, as a new program on the desktop gets them. Empty when Windows does not
    /// tell.
    pub fn own() -> Vec<u16> {
        let mut token = ptr::null_mut();
        let mut block = ptr::null_mut();
        // SAFETY: the token and the block are used only after the call that makes them succeeded, and given back once.
        // The block ends with two zeros in a row, so nothing is read behind it.
        unsafe {
            let access = TOKEN_QUERY | TOKEN_DUPLICATE;
            if OpenProcessToken(GetCurrentProcess(), access, &mut token) == 0 {
                return vec![];
            }
            let is_made = CreateEnvironmentBlock(&mut block, token, 0) != 0;
            CloseHandle(token);
            if !is_made {
                return vec![];
            }
            let start = block.cast::<u16>().cast_const();
            let mut length = 0;
            while *start.add(length) != 0 || *start.add(length + 1) != 0 {
                length += 1;
            }
            let own = slice::from_raw_parts(start, length).to_vec();
            DestroyEnvironmentBlock(block);
            own
        }
    }
}

#[cfg(test)]
mod tests {
    use super::entries;

    #[test]
    fn a_block_is_read_without_what_is_no_variable() {
        let block = "COMPUTERNAME=PC-7\0=C:=C:\\Games\0EMPTY=\0odd\0A=b=c";
        let block: Vec<u16> = block.encode_utf16().collect();
        let all = [("COMPUTERNAME", "PC-7"), ("EMPTY", ""), ("A", "b=c")];
        let all = all.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(entries(&block), all);
        assert!(entries(&[]).is_empty());
    }
}
