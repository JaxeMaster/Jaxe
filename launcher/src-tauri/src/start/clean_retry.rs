//! Match only the recurring breakpoint within a single exception record.
fn header(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let image = lower
        .strip_prefix("jaxe: unhandled exception 0x80000003 at ")?
        .strip_suffix("+0x55aa57a")?;
    let tag = image.strip_prefix("jaxe-image-")?.strip_suffix(".dll")?;
    (!tag.is_empty() && tag.bytes().all(|c| c.is_ascii_hexdigit())).then(|| image.to_owned())
}

fn frame(line: &str, index: &str, image: &str, offset: &str) -> bool {
    let Some(address) = line.trim_start_matches(' ').strip_prefix(index) else {
        return false;
    };
    line.starts_with(' ')
        && address
            .trim_start_matches(' ')
            .eq_ignore_ascii_case(&format!("{image}+{offset}"))
}

pub(super) fn matches_crash(log: &str) -> bool {
    let mut lines = log.lines();
    while let Some(line) = lines.next() {
        if !line
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("jaxe:"))
        {
            continue;
        }
        let Some(image) = header(line) else {
            continue;
        };
        let mut tail = lines.clone();
        for _ in 0..=8 {
            let Some(first) = tail.next() else {
                break;
            };
            if !first.starts_with(' ') {
                break;
            }
            if frame(first, "#0 ", &image, "0x55aa57a") {
                let mut next = tail.clone();
                if next
                    .next()
                    .is_some_and(|l| frame(l, "#1 ", &image, "0x69dfa"))
                    && next
                        .next()
                        .is_some_and(|l| frame(l, "#2 ", &image, "0x4fac3d7"))
                {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn manual(extra: &str) -> bool {
    extra
        .split(';')
        .filter_map(|s| s.split_once('='))
        .any(|(name, _)| {
            matches!(
                name.trim().to_ascii_uppercase().as_str(),
                "JAXE_NO_MODS" | "JAXE_FG_MODULE" | "JAXE_FG_ROUTE" | "JAXE_FSR_FG_SWAPCHAIN"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unrelated_or_partial_stacks_do_not_match() {
        let line = "jaxe: unhandled exception 0x80000003 at jaxe-image-abcdef.dll+0x55aa57a\r\n";
        let stack = "  #0 jaxe-image-abcdef.dll+0x55aa57a\r\n  #1 jaxe-image-abcdef.dll+0x69dfa\r\n  #2 jaxe-image-abcdef.dll+0x4fac3d7";
        assert!(matches_crash(&format!("{line}{stack}")));
        assert!(matches_crash(&format!(
            "{line}{}{stack}",
            "  more\n".repeat(8)
        )));
        assert!(!matches_crash(&format!(
            "{line}{}{stack}",
            "  more\n".repeat(9)
        )));
        assert!(!matches_crash(&format!(
            "{line}{}",
            stack.replacen("abcdef", "bbbb", 1)
        )));
        assert!(!matches_crash(&format!("{line}other\n{stack}")));
        assert!(!matches_crash(&format!("note: {line}{stack}")));
        assert!(!matches_crash(&format!(
            "{line}{}",
            stack.replace("0x69dfa", "0x69dfb")
        )));
    }
    #[test]
    fn custom_mod_and_frame_routes_win() {
        assert!(!manual("JAXE_LOG=info;JAXE_NO_MODS_EXTRA=on"));
        for k in ["NO_MODS", "FG_MODULE", "FG_ROUTE", "FSR_FG_SWAPCHAIN"] {
            assert!(manual(&format!("JAXE_LOG=info; jaxe_{k} =0")));
        }
    }
}
