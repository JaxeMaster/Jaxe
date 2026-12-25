//! Advanced switches, `Extra`: the one setting that can have anything in it. An assistant sees what is not private, and
//! cannot lose what it does not see.

use super::short;
use crate::reports::Reading;
use crate::schema::{new_places, schema};

/// What stands for a private value. An assistant can send it back, and the value stays.
pub const PRIVATE: &str = "<redacted>";

/// The switches as an assistant may see them.
pub fn shown(switches: &str, reading: &Reading) -> String {
    let all: Vec<_> = entries(switches)
        .map(|entry| shown_entry(entry, reading))
        .collect();
    all.join(";")
}

fn entries(switches: &str) -> impl Iterator<Item = &str> {
    let entries = switches.split(';').map(str::trim);
    entries.filter(|entry| !entry.is_empty())
}

/// The whole entry, or one without its value when that can be private. A report also hides every value it does not know.
fn shown_entry(entry: &str, reading: &Reading) -> String {
    let (name, value) = entry.split_once('=').unwrap_or_default();
    let (name, value) = (name.trim(), value.trim());
    // Those of the launcher's own switches are sizes, names of modes and numbers of shaders.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "_.,+-".contains(c);
    let is_own = is_known(name) && value.chars().all(is_plain) && reading.text(value) == value;
    // Other names mean nothing to the engine, and nobody knows what they are for.
    let is_jaxe = name
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case("JAXE_"));
    if is_own || (is_jaxe && reading.text(entry) == entry) {
        return entry.to_owned();
    }
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if !name.is_empty() && name.chars().all(is_name) && reading.text(name) == name {
        format!("{name}={PRIVATE}")
    } else {
        PRIVATE.to_owned()
    }
}

/// Whether the launcher itself offers the switch, in its list or with a fix.
fn is_known(name: &str) -> bool {
    let listed = schema().switches.iter().map(|switch| &switch.name);
    let fixes = schema().fixes.iter().flat_map(|fix| &fix.switches);
    let mut all = listed.chain(fixes.map(|(name, _)| name));
    all.any(|known| known.eq_ignore_ascii_case(name))
}

/// Whether an assistant can put this entry in. What it could not see afterwards, it could not take out again either.
fn may_add(entry: &str, reading: &Reading) -> Result<(), String> {
    let name = entry.split('=').next().unwrap_or_default().trim();
    if name.to_uppercase().starts_with("JAXE_COOP") {
        return Err(format!(
            "`{}` belongs to co-op, which opens a connection to other PCs. Only the player can set that up, in the \
             launcher's window: System, Advanced switches.",
            short(name)
        ));
    }
    if shown_entry(entry, reading).contains(PRIVATE) {
        return Err(format!(
            "The launcher does not know `{}` or this value, and would keep it from you as private. The player can write \
             it in the launcher's window: System, Advanced switches.",
            short(name)
        ));
    }
    Ok(())
}

/// The switches as they are saved, for a new list from an assistant. One without its value stands for the one that is
/// in `old`.
pub fn written(old: &str, value: &str, reading: &Reading) -> Result<String, String> {
    let mut private: Vec<_> = entries(old)
        .map(|entry| (shown_entry(entry, reading), entry))
        .filter(|(shown, _)| shown.contains(PRIVATE))
        .collect();
    let mut all = vec![];
    for entry in entries(value) {
        if let Some(at) = private.iter().position(|(shown, _)| shown == entry) {
            all.push(private.remove(at).1);
            continue;
        }
        if entry.contains(PRIVATE) {
            return Err(format!(
                "There is no entry `{}` in `Extra`. {PRIVATE} can only stand for what `get_setting` shows that \
                 way.",
                short(entry)
            ));
        }
        all.push(entry);
    }
    if let Some((shown, _)) = private.first() {
        return Err(format!(
            "`{shown}` in `Extra` is private, and gone for good without it in the new value. Keep it in there as \
             it is, or ask the player to take it out in the launcher's window."
        ));
    }
    let new = all.join(";");
    if !new_places(old, &new).is_empty() {
        return Err(
            "Switches that name files, folders or addresses need the player's consent, which only the launcher's \
             window can ask for. The player can write them there: System, Advanced switches."
                .to_owned(),
        );
    }
    let accepted = schema().accept("Extra", &new);
    let accepted = accepted.ok_or("`Extra` has to be one line of 16,000 letters at most.")?;
    for entry in entries(&accepted) {
        if !entries(old).any(|own| own == entry) {
            may_add(entry, reading)?;
        }
    }
    Ok(accepted)
}
