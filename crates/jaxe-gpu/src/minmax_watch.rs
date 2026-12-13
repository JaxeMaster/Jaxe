//! Names the programs translated with `JAXE_SHADER_OPT` bit 4096 (the exact float
//! maximum and minimum by a float compare, `jaxe_shader::emit::OPT_MINMAX_EQUAL`)
//! where the card fails, so that a crash with the bit on tells whether it can be
//! the cause.
//!
//! A translation made with the bit counts the maxima and minima it made in the
//! bit's form (`jaxe_shader::emit::take_minmax_equal_made`); a program that has any
//! is kept by its hash in `minmax-equal-programs.txt` in the shader cache folder,
//! so the programs served from the cache in later runs are known too (with the
//! bit, the cache key changes with the lowering's own text, so every cached
//! translation of the bit was made with this list kept). At a host GPU failure
//! (`crate::host::fail`) the programs the failure names (the pipelines being made,
//! and with crash data the work in flight) are looked up: those that have the
//! form are named, or the failure is said to name none.
//!
//! Without crash data (`JAXE_D3D12_DRED`) a device removal does not say which
//! program ran on the card; the pipelines being made are what it names then.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// Programs translated this run (from the cache too; a quad mask variant counts
/// once more), and those of them that have the bit's form: what share of all programs has it, against which the share of
/// the programs a failure names is read. About half of the title's programs have
/// the form, and a failure names every pipeline of the lists in flight (hundreds):
/// most failures name programs with it whatever their cause.
static SEEN: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Whether the bit is on.
fn on() -> bool {
    jaxe_shader::emit::shader_opt() & jaxe_shader::emit::OPT_MINMAX_EQUAL != 0
}

/// The list's file, in the shader cache folder.
fn file() -> Option<std::path::PathBuf> {
    std::env::var_os("JAXE_CACHE_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("minmax-equal-programs.txt"))
}

/// The programs known to have the form: hash, maxima and minima in it.
fn known() -> &'static Mutex<HashMap<String, u32>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let mut known = HashMap::new();
        if let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                let mut words = line.split_whitespace();
                if let (Some(hash), Some(made)) = (words.next(), words.next().and_then(|n| n.parse().ok())) {
                    known.insert(hash.to_owned(), made);
                }
            }
        }
        tracing::info!(
            programs = known.len(),
            list = %file().map_or_else(|| "none (JAXE_CACHE_DIR unset)".to_owned(), |f| f.display().to_string()),
            "JAXE_SHADER_OPT bit 4096 (exact float max/min by a compare) is on: the programs translated with its \
             form are listed, and a GPU failure names those it involves"
        );
        Mutex::new(known)
    })
}

/// Before a translation on this thread: drops a count left from another.
pub(crate) fn before_translation() {
    if on() {
        let _ = jaxe_shader::emit::take_minmax_equal_made();
    }
}

/// After the translation of program `hash` on this thread (none made where it came
/// from the cache): keeps the program if it has the bit's form.
pub(crate) fn translated(hash: &str) {
    if !on() {
        return;
    }
    let made = jaxe_shader::emit::take_minmax_equal_made();
    let mut known = known().lock().unwrap_or_else(|e| e.into_inner());
    SEEN[0].fetch_add(1, Relaxed);
    if made > 0 || known.contains_key(hash) {
        SEEN[1].fetch_add(1, Relaxed);
    }
    if made == 0 || known.get(hash) == Some(&made) {
        return;
    }
    known.insert(hash.to_owned(), made);
    if let Some(f) = file() {
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&f)
            .and_then(|mut out| writeln!(out, "{hash} {made}"));
        if let Err(e) = written {
            tracing::warn!(error = %e, file = %f.display(), "JAXE_SHADER_OPT bit 4096: its list of programs was not written");
        }
    }
}

/// At a host GPU failure: what `text` (the failure and its context) says of the
/// bit, or nothing where it is off.
pub(crate) fn note(text: &str) -> Option<String> {
    if !on() {
        return None;
    }
    let known = known().lock().unwrap_or_else(|e| e.into_inner());
    let seen = (SEEN[0].load(Relaxed), SEEN[1].load(Relaxed));
    Some(note_of(text, &known, jaxe_shader::emit::shader_opt(), seen))
}

/// [`note`] with the programs known to have the form, the `JAXE_SHADER_OPT` value
/// of the run, and the programs this run translated and those of them with the
/// form ([`SEEN`]).
fn note_of(text: &str, known: &HashMap<String, u32>, opt: u32, seen: (u64, u64)) -> String {
    // Program hashes: runs of exactly 16 hexadecimal digits.
    let mut named: Vec<&str> = text
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|w| {
            w.len() == 16
                && w.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .collect();
    named.sort_unstable();
    named.dedup();
    let with: Vec<String> = named
        .iter()
        .filter_map(|h| known.get(*h).map(|n| format!("{h} ({n})")))
        .collect();
    // The bit off and every other bit as it is: 511 (said here before) also turned the plain legacy multiply on
    // (256, a bit for measuring that is not exact) and the launcher's 16-bit bits off.
    let without = opt & !jaxe_shader::emit::OPT_MINMAX_EQUAL;
    if named.is_empty() {
        format!(
            "JAXE_SHADER_OPT bit 4096 is on; the failure names no program (crash data off: JAXE_D3D12_DRED=1 names the work in flight). If failures like this stop with JAXE_SHADER_OPT={} (the bit off, every other bit as now), the bit was the cause",
            without
        )
    } else if with.is_empty() {
        format!(
            "JAXE_SHADER_OPT bit 4096 is on; none of the {} programs the failure names has its form (of {}              programs known to): not the bit's programs",
            named.len(),
            known.len()
        )
    } else {
        // The share of all the run's programs that have the form: a failure that names them no more often than
        // that does not point at the bit.
        let base = match seen {
            (all, have) if all > 0 => format!(
                "; of the {all} programs this run translated, {}% have it, of those the failure names {}%",
                have * 100 / all,
                with.len() * 100 / named.len()
            ),
            _ => String::new(),
        };
        format!(
            "JAXE_SHADER_OPT bit 4096 is on; {} of the {} programs the failure names have its form (maxima and minima in it): {}{base}. If failures keep naming the same ones, set JAXE_SHADER_OPT={} (the bit off, every other bit as now)",
            with.len(),
            named.len(),
            with.join(", "),
            without
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_programs_with_the_form() {
        let known: HashMap<String, u32> = [("34defc7404df1a0c".to_owned(), 3)].into();
        // A pipeline (32 digits) is no program; programs are 16.
        let text = "make of c5a2f2be0b44dd6810dc66864694f62b [mesh 34defc7404df1a0c, pixel c9ad2037b4311fa6]";
        let said = note_of(text, &known, 200_959, (0, 0));
        assert!(
            said.contains("1 of the 2 programs") && said.contains("34defc7404df1a0c (3)"),
            "{said}"
        );
        let said = note_of(
            "make of x [mesh 94f077dd4f70f816, pixel 783a25aa42135082]",
            &known,
            200_959,
            (0, 0),
        );
        assert!(said.contains("none of the 2 programs"), "{said}");
        let said = note_of("device removed: 0x887A0020", &known, 200_959, (0, 0));
        assert!(said.contains("names no program"), "{said}");
        // The value without the bit here too, not 511.
        assert!(
            said.contains("JAXE_SHADER_OPT=196863 (the bit off") && !said.contains("=511"),
            "{said}"
        );
    }

    #[test]
    fn says_the_share_of_all_programs_and_the_value_without_the_bit() {
        let known: HashMap<String, u32> = [("34defc7404df1a0c".to_owned(), 3)].into();
        let text = "[mesh 34defc7404df1a0c, pixel c9ad2037b4311fa6]";
        let said = note_of(text, &known, 200_959, (1000, 520));
        assert!(said.contains("of the 1000 programs this run translated, 52% have it, of those the failure names 50%"), "{said}");
        // The launcher's value (200959) less 4096: the plain legacy multiply (256) stays off.
        assert!(
            said.contains("set JAXE_SHADER_OPT=196863 (the bit off"),
            "{said}"
        );
        assert_eq!(196_863 & jaxe_shader::emit::OPT_PLAIN_LEGACY_MUL, 0);
        assert!(!said.contains("=511"), "{said}");
        // No programs counted (a failure before any translation): no share said.
        assert!(!note_of(text, &known, 200_959, (0, 0)).contains("this run translated"));
    }
}
