//! Windows Classic handles options tied to its graphics plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Launch,
}

pub(crate) fn needs_classic<'a>(action: Action, get: impl Fn(&str) -> &'a str) -> bool {
    let is = |key: &str, val: &str| get(key).eq_ignore_ascii_case(val);
    match action {
        Action::Launch => is("FrameGen", "NoExcuse-FG (OptiScaler)"),
    }
}

#[cfg(any(windows, test))]
pub(super) fn same_script(approved: &[u8], actual: &[u8]) -> bool {
    if approved.is_empty() {
        return false;
    }
    if approved == actual {
        return true;
    }
    // Only the checkout's CRLF conversion can differ, including on the last line.
    fn lf(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &b in bytes {
            if b == b'\n' && out.last() == Some(&b'\r') {
                out.pop();
            }
            out.push(b);
        }
        out
    }
    lf(approved) == lf(actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn route(action: Action, s: &[(&str, &str)]) -> bool {
        needs_classic(action, |key| {
            s.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| *v)
        })
    }
    #[test]
    fn ordinary_play_and_disabled_mods_keep_their_path() {
        let channel = ("KeroseneChannel", "Latest upstream");
        let enabled = ("Kerosene", "On");
        assert!(!route(Action::Launch, &[]));
        assert!(!route(Action::Launch, &[channel]));
        assert!(!route(Action::Launch, &[channel, enabled, ("Mods", "Off")]));
        assert!(!route(Action::Launch, &[channel, enabled]));
    }
    #[test]
    fn only_active_provider_affects_play() {
        let sr = ("Upscaler", "NoExcuse-SR");
        let driver = ("GraphicsDriver", "RADV (Experimental)");
        assert!(!route(Action::Launch, &[("NoExcuseMode", "Performance")]));
        assert!(!route(Action::Launch, &[sr]));
        assert!(route(
            Action::Launch,
            &[("FrameGen", "NoExcuse-FG (OptiScaler)")]
        ));
        assert!(!route(Action::Launch, &[("FrameGen", "ANR 2x (Native)")]));
        assert!(!route(
            Action::Launch,
            &[("Upscaler", "ANR RR (Experimental)")]
        ));
        assert!(!route(
            Action::Launch,
            &[("FrameGen", "ANR 2x (OptiScaler)"), ("Upscaler", "FSR")]
        ));
        assert!(!route(
            Action::Launch,
            &[("Upscaler", "FSR 4 FP8 Exact (RX 9000)")]
        ));
        assert!(!route(
            Action::Launch,
            &[("Upscaler", "FSR 4 INT8 Exact (RX 6000/7000)")]
        ));
        assert!(!route(Action::Launch, &[driver]));
    }
    #[test]
    fn only_windows_line_endings_may_differ() {
        let body = b"one\r\ntwo\r\n";
        assert!(same_script(body, b"one\ntwo\n"));
        for changed in [
            b"one\rtwo\n".as_slice(),
            b"one\ntwo",
            b"one\ntwo\nthree",
            b"one\ntwo\r\r\n",
            b"",
        ] {
            assert!(!same_script(body, changed));
        }
    }
}
