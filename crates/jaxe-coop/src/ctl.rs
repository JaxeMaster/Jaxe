//! Co-op's control for other modules in the process (jaxe-menu's Co-op pages), behind two
//! C exports of `jaxe.exe` (`jaxe_coop_status`, `jaxe_coop_command`: the program's own
//! glue calls these), text in and text out, so that no struct's layout is shared between
//! two builds.
//!
//! - [`status_into`]: [`crate::control::status_text`]'s `key=value` lines into `buf` (cut
//!   to `len`); the length they need.
//! - [`command_into`]: runs one command of [`crate::control::HELP`]; the answer ("ok ..."
//!   or "error ...") into `out`, its length returned.
//!
//! Both are cheap and never wait on the game: a command for the game is queued for its
//! next tick.

/// Copies `text` into `out` (at most `len` bytes); the length of `text`.
///
/// # Safety
/// `out` is null or writable for `len` bytes.
unsafe fn give(text: &str, out: *mut u8, len: usize) -> usize {
    if !out.is_null() {
        let n = text.len().min(len);
        // SAFETY: the caller's promise; `n` is at most `len`.
        unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, n) };
    }
    text.len()
}

/// # Safety
/// `buf` is null or writable for `len` bytes.
pub unsafe fn status_into(buf: *mut u8, len: usize) -> usize {
    let text = std::panic::catch_unwind(crate::control::status_text).unwrap_or_default();
    // SAFETY: the caller's promise.
    unsafe { give(&text, buf, len) }
}

/// # Safety
/// `line` is readable for `line_len` bytes; `out` is null or writable for `out_len` bytes.
pub unsafe fn command_into(
    line: *const u8,
    line_len: usize,
    out: *mut u8,
    out_len: usize,
) -> usize {
    let line = if line.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's promise.
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(line, line_len) }).into_owned()
    };
    let answer = match std::panic::catch_unwind(|| crate::control::command(&line)) {
        Ok(Ok(said)) => format!("ok {said}"),
        Ok(Err(why)) => format!("error {why}"),
        Err(_) => "error the command panicked".to_owned(),
    };
    // SAFETY: the caller's promise.
    unsafe { give(&answer, out, out_len) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_cut_to_the_buffer_and_say_their_length() {
        let mut buf = [0u8; 8];
        let line = b"fly away";
        // SAFETY: our buffers and their lengths.
        let n = unsafe { command_into(line.as_ptr(), line.len(), buf.as_mut_ptr(), buf.len()) };
        assert!(n > buf.len());
        assert_eq!(&buf, b"error \"f");
        // SAFETY: a null buffer only asks for the length.
        // (Other tests in this crate change the state it reads: room to spare.)
        let need = unsafe { status_into(std::ptr::null_mut(), 0) };
        assert!(need > 0);
        let mut all = vec![0u8; need + 4096];
        // SAFETY: as above.
        let n = unsafe { status_into(all.as_mut_ptr(), all.len()) };
        assert!(String::from_utf8_lossy(&all[..n.min(all.len())]).starts_with("loaded="));
    }
}
