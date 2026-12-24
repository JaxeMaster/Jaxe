//! What a library in the mods folder is, by the functions it exports: read from its ELF dynamic
//! symbol table, without loading it.

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use object::read::ReadCache;
use object::read::elf::ElfFile64;
use object::{LittleEndian, Object, ObjectSymbol, SymbolKind};

use super::events::HOST;

/// How the entry of a mod ends, after its host's name: this interface, then the two older ones
/// [`super::compat`] runs.
const ENTRIES: [&str; 3] = ["_mod_entry", "_mod_v2", "_mod_v1"];

/// The functions the library at `path` exports. None if it cannot be read as a library, which
/// opening it then reports.
pub(super) fn functions(path: &Path) -> Vec<String> {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let Ok(file) = OpenOptions::new().read(true).custom_flags(flags).open(path) else {
        return Vec::new();
    };
    let data = ReadCache::new(file);
    let Ok(library) = ElfFile64::<LittleEndian, _>::parse(&data) else {
        return Vec::new();
    };
    library
        .dynamic_symbols()
        .filter(|symbol| symbol.is_definition() && symbol.kind() == SymbolKind::Text)
        .filter_map(|symbol| symbol.name().ok().map(str::to_owned))
        .collect()
}

/// What a mod calls its host, which its entry and that host's events are named after: [`HOST`] if
/// it has any entry for this one, else the one other host of the same interface it was built for.
/// `None` if it exports no entry.
pub(super) fn host(functions: &[String]) -> Result<Option<&str>, String> {
    let hosts = ENTRIES.map(|entry| {
        functions
            .iter()
            .filter_map(|name| name.strip_suffix(entry))
            .filter(|host| !host.is_empty())
            .collect::<Vec<_>>()
    });
    if hosts.iter().flatten().any(|&host| host == HOST) {
        return Ok(Some(HOST));
    }
    match hosts
        .iter()
        .find(|hosts| !hosts.is_empty())
        .map(Vec::as_slice)
    {
        None => Ok(None),
        Some(&[host]) => Ok(Some(host)),
        Some(hosts) => Err(format!(
            "has mod entries for several other hosts ({}) and none for Jaxe",
            hosts.join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::mods::{HostServices, InitEnv, discover_packages, input, save_enabled_override};

    use super::*;

    #[test]
    fn a_mod_s_host_is_this_one_first_then_the_only_other_of_its_newest_interface() {
        for (exports, want) in [
            (
                &["other_mod_entry", "jaxe_mod_entry"][..],
                Some(Some("jaxe")),
            ),
            (&["other_mod_entry", "jaxe_mod_v1"], Some(Some("jaxe"))),
            (&["tick", "other_mod_entry"], Some(Some("other"))),
            (
                &["one_mod_v2", "two_mod_v2", "other_mod_entry"],
                Some(Some("other")),
            ),
            (&["other_mod_v1", "other_mod_v2"], Some(Some("other"))),
            (&["one_mod_entry", "two_mod_entry"], None),
            (
                &["_mod_entry", "mod_entry", "other_mod_entry_old"],
                Some(None),
            ),
            (&[], Some(None)),
        ] {
            let exports: Vec<_> = exports.iter().map(|&name| name.to_owned()).collect();
            assert_eq!(host(&exports).ok(), want, "{exports:?}");
        }
    }

    /// Libraries built with the published header, loaded as at a start.
    #[test]
    fn a_library_loads_by_its_own_or_one_other_host_s_entry() {
        const EVENTS: &str = r#"
            static const jaxe_host_api_t *api;
            static void heard(uintptr_t user, jaxe_utf8_t name, jaxe_utf8_t payload) { api->log(api->ctx, JAXE_LOG_INFO, name); }
            ENTRY(other_mod_entry) {
                api = host;
                return host->events.subscribe(host->events.ctx, JAXE_UTF8_LIT("other:hud.level"), heard, 0)
                    && host->events.emit(host->events.ctx, JAXE_UTF8_LIT("other:hud.query"), JAXE_UTF8_LIT(""), 0);
            }"#;
        let dir = tempfile::tempdir().unwrap();
        let build = |library: &Path, code: &str| {
            let mut cc = Command::new("cc")
                .args(["-shared", "-fPIC", "-I"])
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../jaxe-mod/include"))
                .arg("-o")
                .arg(library)
                .args(["-x", "c", "-"])
                .stdin(Stdio::piped())
                .spawn()
                .expect("invoke cc");
            let head = "#include \"jaxe_mod.h\"\n#define ENTRY(name) bool name(const jaxe_host_api_t *host, jaxe_mod_callbacks_t *callbacks)\n";
            cc.stdin
                .take()
                .unwrap()
                .write_all([head, code].concat().as_bytes())
                .unwrap();
            assert!(cc.wait().unwrap().success(), "{code}");
        };
        let cases = [
            (
                "own-first",
                "ENTRY(other_mod_entry) { return false; } ENTRY(jaxe_mod_entry) { return true; }",
                Ok(()),
            ),
            ("other", EVENTS, Ok(())),
            (
                "other-older",
                "bool other_mod_v2(void) { return true; } bool other_mod_v1(void) { return false; }",
                Ok(()),
            ),
            (
                "two-others",
                "ENTRY(one_mod_entry) { return true; } ENTRY(two_mod_entry) { return true; }",
                Err("several other hosts"),
            ),
            (
                "no-entry",
                "int other_mod_entry;",
                Err("missing symbol jaxe_mod_entry"),
            ),
        ];
        for (id, code, _) in cases {
            build(&dir.path().join(format!("{id}.so")), code);
            save_enabled_override(dir.path(), id, true).unwrap();
        }

        let mut env = InitEnv::new(
            dir.path(),
            0x10000,
            0x1000,
            0,
            HostServices::noop(),
            input::InputState::new(),
        );
        let mut loaded = Vec::new();
        let plan = discover_packages(dir.path());
        for (id, _, want) in cases {
            let package = plan.all.iter().find(|package| package.id == id).unwrap();
            let got = env
                .open(package, package.library.as_deref().unwrap())
                .map(|instance| loaded.push(instance));
            match want {
                Ok(()) => assert_eq!(got, Ok(()), "{id}"),
                Err(why) => assert!(
                    got.as_ref().is_err_and(|got| got.contains(why)),
                    "{id}: {got:?}"
                ),
            }
        }
        env.finish(loaded, false, |_| Ok(()))
            .unwrap()
            .shutdown(false);
        let heard = std::fs::read_to_string(dir.path().join(".jaxe/logs/other.log")).unwrap();
        assert_eq!(heard, "[INFO] other:hud.level\n");
    }
}
