//! What a library in the mods folder is, by the functions it exports: read from its ELF dynamic
//! symbol table, without loading it.

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use object::read::ReadCache;
use object::read::elf::{ElfFile64, FileHeader, ProgramHeader};
use object::{LittleEndian, Object, ObjectSymbol, SymbolKind, elf};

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

/// Why the library at `path` cannot be a mod, if its exports tell.
pub(super) fn refusal(path: &Path) -> Option<String> {
    let functions = functions(path);
    match host(&functions) {
        Err(why) => Some(why),
        Ok(None)
            if functions
                .iter()
                .any(|name| name == "vise_core_bootstrap" || name == "vise_plugin_init") =>
        {
            Some("belongs to VISE; switch VISE on at the top of the Mods page instead".to_owned())
        }
        Ok(_) => None,
    }
}

/// Why this host could not load the library at `path` as a mod, as far as the file tells: it is cut
/// short, made for another processor, or has no entry. Stricter than [`refusal`], for a file that
/// is about to take the place of a working one. What it needs of the system is not looked at.
pub(super) fn unusable(path: &Path) -> Option<String> {
    if let Some(why) = refusal(path) {
        return Some(why);
    }
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) => return Some(format!("cannot be read: {error}")),
    };
    let length = file.metadata().map_or(0, |meta| meta.len());
    let data = ReadCache::new(file);
    let Ok(library) = ElfFile64::<LittleEndian, _>::parse(&data) else {
        return Some("is damaged, cut short or not a 64-bit library".to_owned());
    };
    let (header, end) = (library.elf_header(), LittleEndian);
    if header.e_machine(end) != elf::EM_X86_64 || header.e_type(end) != elf::ET_DYN {
        return Some("is not a library for x86-64 Linux".to_owned());
    }
    let mut dynamic = false;
    for segment in library.elf_program_headers() {
        let (offset, size) = segment.file_range(end);
        if offset.checked_add(size).is_none_or(|last| last > length) {
            return Some("is cut short".to_owned());
        }
        dynamic |= segment.p_type(end) == elf::PT_DYNAMIC;
    }
    // The loader looks for this host's own entry by name alone, so assembly without a type counts.
    let own = |name: &str| name.strip_prefix(HOST).is_some_and(|entry| ENTRIES.contains(&entry));
    let untyped = || {
        library.dynamic_symbols().any(|symbol| {
            symbol.is_definition() && symbol.kind() == SymbolKind::Unknown && symbol.name().is_ok_and(own)
        })
    };
    // Without section headers, which the loader does not need, only the name itself is left to find.
    let bare = || {
        header.e_shoff(end) == 0
            && std::fs::read(path).is_ok_and(|bytes| {
                ENTRIES.iter().any(|entry| memchr::memmem::find(&bytes, format!("\0{HOST}{entry}\0").as_bytes()).is_some())
            })
    };
    let entry = matches!(host(&functions(path)), Ok(Some(_))) || untyped() || bare();
    (!dynamic || !entry).then(|| format!("has no mod entry ({HOST}{}), so Jaxe cannot load it", ENTRIES[0]))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use crate::mods::{
        HostServices, InitEnv, ModStatus, discover_packages, input, last_failure, missing_library,
        save_enabled_override,
    };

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
    fn a_library_loads_by_its_own_or_one_other_host_s_entry_or_says_why_not() {
        const EVENTS: &str = r#"
            static const jaxe_host_api_t *api;
            static void heard(uintptr_t user, jaxe_utf8_t name, jaxe_utf8_t payload) { api->log(api->ctx, JAXE_LOG_INFO, name); }
            ENTRY(other_mod_entry) {
                api = host;
                return host->events.subscribe(host->events.ctx, JAXE_UTF8_LIT("other:hud.level"), heard, 0)
                    && host->events.emit(host->events.ctx, JAXE_UTF8_LIT("other:hud.query"), JAXE_UTF8_LIT(""), 0);
            }"#;
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let gone = elsewhere.path().join("libgone.so.1");
        let build = |library: &Path, code: &str, link: &[&str]| {
            let mut cc = Command::new("cc")
                .args(["-shared", "-fPIC", "-I"])
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../jaxe-mod/include"))
                .arg("-o")
                .arg(library)
                .args(["-x", "c", "-"])
                .args(link)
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
        build(
            &gone,
            "int gone(void) { return 1; }",
            &["-Wl,-soname,libgone.so.1"],
        );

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
            (
                "vise",
                "void vise_core_bootstrap(void) {}",
                Err("belongs to VISE; switch VISE on"),
            ),
            (
                "too-new",
                "ENTRY(jaxe_mod_entry) { return host->size >= sizeof *host + 8; }",
                Err("it may need a newer Jaxe"),
            ),
            (
                "says-why",
                "ENTRY(jaxe_mod_entry) { host->log(host->ctx, JAXE_LOG_ERROR, JAXE_UTF8_LIT(\"unknown title\\nat 7\")); return false; }",
                Err("mod refused initialization: unknown title"),
            ),
            (
                "needs-gone",
                "int gone(void); ENTRY(jaxe_mod_entry) { return gone(); }",
                Err("needs the library libgone.so.1, which"),
            ),
        ];
        for (id, code, _) in cases {
            let link = ["-x", "none", gone.to_str().unwrap()];
            build(
                &dir.path().join(format!("{id}.so")),
                code,
                if id == "needs-gone" { &link } else { &[] },
            );
            save_enabled_override(dir.path(), id, true).unwrap();
        }
        drop(elsewhere);

        let env = || {
            InitEnv::new(
                dir.path(),
                0x10000,
                0x1000,
                0,
                HostServices::noop(),
                input::InputState::new(),
            )
        };
        let mut start = env();
        let mut loaded = Vec::new();
        let plan = discover_packages(dir.path());
        for (id, _, want) in cases {
            let package = plan.all.iter().find(|package| package.id == id).unwrap();
            let got = match &package.status {
                ModStatus::Failed(why) => Err(why.clone()),
                _ => start
                    .open(package, package.library.as_deref().unwrap())
                    .map(|instance| loaded.push(instance)),
            };
            match want {
                Ok(()) => assert_eq!(got, Ok(()), "{id}"),
                Err(why) => assert!(
                    got.as_ref().is_err_and(|got| got.contains(why)),
                    "{id}: {got:?}"
                ),
            }
        }
        start
            .finish(loaded, false, |_| Ok(()))
            .unwrap()
            .shutdown(false);
        let heard = std::fs::read_to_string(dir.path().join(".jaxe/logs/other.log")).unwrap();
        assert_eq!(heard, "[INFO] other:hud.level\n");

        // A start that gives up on the title keeps no mod, whatever each one said.
        assert!(
            env()
                .load(plan, true, |_| anyhow::bail!("another title"))
                .is_err()
        );
        let why = |id: &str| last_failure(dir.path(), &dir.path().join(format!("{id}.so")));
        assert_eq!(
            why("own-first").as_deref(),
            Some("Jaxe could not start any mod: another title")
        );
        assert_eq!(
            why("says-why").as_deref(),
            Some("mod refused initialization: unknown title")
        );

        let older =
            "/usr/lib/libc.so.6: version `GLIBC_2.99' not found (required by /mods/.jaxe-mod-1)";
        let why = missing_library(older, Path::new("/mods/.jaxe-mod-1"));
        assert_eq!(
            why.as_deref(),
            Some("needs GLIBC_2.99, which is newer than this system's /usr/lib/libc.so.6")
        );
    }
}
