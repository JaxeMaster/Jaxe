//! The switches a fix puts into Advanced switches (`Extra`), beside those the player has there.

use crate::schema::schema;

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `Get-ExtraItems`: the entries as `NAME=value`.
fn entries(extra: &str) -> impl Iterator<Item = &str> {
    extra.split(';').map(str::trim).filter(|e| !e.is_empty())
}

fn parts(entry: &str) -> (&str, &str) {
    entry.split_once('=').unwrap_or((entry, ""))
}

/// Whether a switch takes a comma list, of which a fix only sets its own entry.
fn is_list(name: &str) -> bool {
    schema().switch_lists.iter().any(|n| same(n, name))
}

fn listed<'a>(value: &'a str, without: &'a str) -> impl Iterator<Item = &'a str> {
    let items = value.split(',').map(str::trim);
    items.filter(move |v| !v.is_empty() && !same(v, without))
}

/// Whether there is an entry for the switch, whatever its value.
pub fn mentions(extra: &str, name: &str) -> bool {
    entries(extra).any(|e| e.contains('=') && same(parts(e).0, name))
}

/// `Test-ExtraSwitch`. The first entry of a switch decides.
pub fn has(extra: &str, name: &str, value: &str) -> bool {
    let entry = entries(extra).map(parts).find(|(n, _)| same(n, name));
    entry.is_some_and(|(_, set)| holds(name, set.trim(), value))
}

/// Whether the value a switch is set to is this one, or has it in its list.
pub fn holds(name: &str, set: &str, value: &str) -> bool {
    if is_list(name) {
        set.split(',').any(|v| same(v.trim(), value))
    } else {
        same(set, value)
    }
}

/// `Add-ExtraSwitch`.
pub fn with(extra: &str, name: &str, value: &str) -> String {
    let mut found = false;
    let mut out: Vec<String> = vec![];
    for entry in entries(extra) {
        let (n, set) = parts(entry);
        if !same(n, name) {
            out.push(entry.to_owned());
            continue;
        }
        found = true;
        if is_list(name) {
            let all: Vec<_> = listed(set, value).chain([value]).collect();
            out.push(format!("{name}={}", all.join(",")));
        } else {
            out.push(format!("{name}={value}"));
        }
    }
    if !found {
        out.push(format!("{name}={value}"));
    }
    out.join(";")
}

/// `Remove-ExtraSwitch`: the whole entry whatever its value, or this value out of a list.
pub fn without(extra: &str, name: &str, value: &str) -> String {
    let mut out: Vec<String> = vec![];
    for entry in entries(extra) {
        let (n, set) = parts(entry);
        if !same(n, name) {
            out.push(entry.to_owned());
        } else if is_list(name) {
            let rest: Vec<_> = listed(set, value).collect();
            if !rest.is_empty() {
                out.push(format!("{name}={}", rest.join(",")));
            }
        }
    }
    out.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fix_only_touches_its_own_entry_of_a_list() {
        let extra = "A=1; jaxe_leave_out = x ;JAXE_LEAVE_OUT=aa, bb";
        assert!(has(extra, "JAXE_LEAVE_OUT", "BB"));
        assert_eq!(
            with(extra, "JAXE_LEAVE_OUT", "cc"),
            "A=1;jaxe_leave_out = x;JAXE_LEAVE_OUT=aa,bb,cc"
        );
        assert_eq!(
            without("JAXE_LEAVE_OUT=aa,bb", "JAXE_LEAVE_OUT", "AA"),
            "JAXE_LEAVE_OUT=bb"
        );
        assert_eq!(
            without("A=1;JAXE_LEAVE_OUT=aa", "JAXE_LEAVE_OUT", "aa"),
            "A=1"
        );
    }

    #[test]
    fn another_switch_with_a_longer_name_is_left_alone() {
        let extra = "JAXE_VSYNC_X=1";
        assert!(!has(extra, "JAXE_VSYNC", "1") && !mentions(extra, "JAXE_VSYNC"));
        assert_eq!(
            with(extra, "JAXE_VSYNC", "1"),
            "JAXE_VSYNC_X=1;JAXE_VSYNC=1"
        );
        assert_eq!(without(extra, "JAXE_VSYNC", "1"), extra);
    }
}
