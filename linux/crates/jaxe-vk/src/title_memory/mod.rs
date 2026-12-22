use std::fmt;

pub(crate) const WINDOW_BYTES: usize = 1 << 37;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutOfWindow {
    pub start: usize,
    pub len: usize,
    pub limit: usize,
}

impl fmt::Display for OutOfWindow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "range {:#x}+{:#x} exceeds title memory window ({:#x})",
            self.start, self.len, self.limit
        )
    }
}

impl std::error::Error for OutOfWindow {}

pub(crate) fn in_window(start: usize, len: usize) -> Result<usize, OutOfWindow> {
    start.checked_add(len).filter(|&end| end <= WINDOW_BYTES).ok_or(OutOfWindow {
        start,
        len,
        limit: WINDOW_BYTES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_past_the_window_or_overflowing_is_refused() {
        assert_eq!(in_window(0x10_0000, 0x4000), Ok(0x10_4000));
        assert_eq!(in_window(WINDOW_BYTES - 8192, 8192), Ok(WINDOW_BYTES));
        assert_eq!(
            in_window(WINDOW_BYTES - 4096, 8192),
            Err(OutOfWindow { start: WINDOW_BYTES - 4096, len: 8192, limit: WINDOW_BYTES })
        );
        assert_eq!(in_window(usize::MAX - 16, 64).unwrap_err().limit, WINDOW_BYTES);
    }
}
