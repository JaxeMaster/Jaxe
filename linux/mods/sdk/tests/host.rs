//! Libraries the tool builds, started as the mod host starts them: opened with RTLD_NOW |
//! RTLD_LOCAL and called through `jaxe_mod_entry` with a `HostApi` and an `Overlay` laid out
//! by the Rust ABI (`crates/jaxe-mod`), whose slots record what the mod calls. Needs `c++`.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, thread};

use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
use jaxe_mod::overlay::Overlay;
use jaxe_mod::{ABI_VERSION, ENTRY_SYMBOL, EntryFn, HostApi, ModCallbacks, Utf8};
use jaxe_mod_sdk::{Api, Kind, Refusal};

/// What a mod called, per host slot.
#[derive(Default)]
struct Calls {
    log: Mutex<Vec<String>>,
    toast: AtomicU32,
    rect: AtomicU32,
    text: AtomicU32,
}

impl Calls {
    fn slots(&self) -> Vec<&'static str> {
        let logged = self.log.lock().unwrap().len() as u32;
        [
            ("log", logged),
            ("toast", self.toast.load(Ordering::Relaxed)),
            ("rect", self.rect.load(Ordering::Relaxed)),
            ("text", self.text.load(Ordering::Relaxed)),
        ]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(slot, _)| slot)
        .collect()
    }
}

fn calls(ctx: usize) -> &'static Calls {
    // SAFETY: every ctx handed to a mod is a leaked Calls.
    unsafe { &*(ctx as *const Calls) }
}

unsafe extern "C" fn log(ctx: usize, _: u8, msg: Utf8) {
    // SAFETY: the mod lends the bytes for the call.
    let line = unsafe { msg.text(4096) }.expect("a UTF-8 log line");
    calls(ctx).log.lock().unwrap().push(line.to_owned());
}
unsafe extern "C" fn toast(ctx: usize, _: Utf8, _: u32) {
    calls(ctx).toast.fetch_add(1, Ordering::Relaxed);
}
unsafe extern "C" fn resolve(_: Utf8) -> u64 {
    0
}
unsafe extern "C" fn invoke(_: u64, _: *const u64, _: usize, _: *mut u64, _: usize) -> bool {
    false
}
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn rect(
    ctx: usize,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
) {
    calls(ctx).rect.fetch_add(1, Ordering::Relaxed);
}
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn text(
    ctx: usize,
    _: f32,
    _: f32,
    _: Utf8,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: i32,
) {
    calls(ctx).text.fetch_add(1, Ordering::Relaxed);
}
unsafe extern "C" fn measure(_: usize, text: Utf8, scale: f32, w: *mut f32, _: *mut f32) {
    // SAFETY: the mod passes a writable width.
    unsafe { *w = text.len as f32 * 8.0 * scale };
}

/// A host table as the loader hands it, holding only the slots the SDK's helpers use. It is
/// kept zeroed past them and never read as a Rust `HostApi`.
fn host(
    calls: &'static Calls,
    abi_version: u32,
    mod_id: &'static str,
) -> Box<MaybeUninit<HostApi>> {
    let mut api = Box::new(MaybeUninit::<HostApi>::zeroed());
    let h = api.as_mut_ptr();
    // SAFETY: each write fills one field of the zeroed table.
    unsafe {
        (&raw mut (*h).abi_version).write(abi_version);
        (&raw mut (*h).size).write(size_of::<HostApi>() as u32);
        (&raw mut (*h).mod_id).write(Utf8::new(mod_id));
        (&raw mut (*h).mod_dir).write(Utf8::new("/mods"));
        (&raw mut (*h).data_dir).write(Utf8::new("/mods/.jaxe/data/mod"));
        (&raw mut (*h).ctx).write(std::ptr::from_ref(calls) as usize);
        (&raw mut (*h).log).write(log);
        (&raw mut (*h).toast).write(toast);
        (&raw mut (*h).natives.resolve).write(resolve);
        (&raw mut (*h).natives.invoke).write(invoke);
    }
    api
}

/// A 1920x1080 overlay surface with only the slots the helpers draw with.
fn draw(calls: &'static Calls, callbacks: &ModCallbacks) {
    let mut surface = MaybeUninit::<Overlay>::zeroed();
    let s = surface.as_mut_ptr();
    // SAFETY: each write fills one field of the zeroed surface.
    unsafe {
        (&raw mut (*s).size).write(size_of::<Overlay>() as u32);
        (&raw mut (*s).ctx).write(std::ptr::from_ref(calls) as usize);
        (&raw mut (*s).width).write(1920.0);
        (&raw mut (*s).height).write(1080.0);
        (&raw mut (*s).rect).write(rect);
        (&raw mut (*s).text).write(text);
        (&raw mut (*s).measure).write(measure);
    }
    let overlay = callbacks.overlay.expect("an overlay callback");
    // SAFETY: the surface is lent for the call, as the HUD thread lends it.
    unsafe { overlay(callbacks.user, surface.as_ptr()) };
}

fn tick(callbacks: &ModCallbacks, frame: u32, dt: f64) {
    let tick = callbacks.tick.expect("a tick callback");
    // SAFETY: as the script thread calls it.
    unsafe { tick(callbacks.user, frame, dt, true) };
}

fn start(library: &Library, host: &MaybeUninit<HostApi>) -> (bool, ModCallbacks) {
    // SAFETY: the C header declares jaxe_mod_entry with this signature (jaxe-mod's tests).
    let entry = unsafe { library.get::<EntryFn>(ENTRY_SYMBOL) }.expect("jaxe_mod_entry");
    let mut callbacks = ModCallbacks::default();
    // SAFETY: as the loader calls it: the table outlives the mod, the callbacks are lent.
    let accepted = unsafe { entry(host.as_ptr(), &mut callbacks) };
    (accepted, callbacks)
}

fn open(path: &Path) -> Library {
    // SAFETY: a library this test built, opened with the host's flags.
    unsafe { Library::open(Some(path), RTLD_NOW | RTLD_LOCAL) }.expect("the host's dlopen")
}

fn leak<T: Default>() -> &'static T {
    Box::leak(Box::default())
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn templates_and_examples_build_into_mods_the_host_starts() {
    let root = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    // Project, its template (None: the example of that name), the host slots its first frame
    // calls.
    let cases: [(&str, Option<Kind>, &[&str]); 4] = [
        ("Script", Some(Kind::Script), &["toast"]),
        ("Tick", Some(Kind::Tick), &["toast"]),
        ("hola", None, &["log", "toast", "rect", "text"]),
        ("pulse", None, &["log", "toast"]),
    ];
    let libraries = thread::scope(|scope| {
        let builds = cases.map(|(name, kind, _)| {
            let project = root.path().join(name);
            let example = examples.join(name);
            scope.spawn(move || {
                match kind {
                    Some(kind) => jaxe_mod_sdk::new(&project, kind).unwrap(),
                    None => copy_tree(&example, &project),
                }
                jaxe_mod_sdk::build(&project, "c++", &[])
                    .unwrap()
                    .library
            })
        });
        builds.map(|build| build.join().unwrap())
    });

    for ((name, _, first_frame), path) in cases.into_iter().zip(libraries) {
        assert_eq!(jaxe_mod_sdk::check(&path), Ok(Api::Native), "{name}");
        let library = open(&path);
        let calls = leak::<Calls>();

        let (accepted, callbacks) = start(&library, &host(calls, ABI_VERSION + 1, name));
        assert!(
            !accepted && callbacks.tick.is_none() && callbacks.overlay.is_none(),
            "{name} started on a host of another ABI"
        );

        let api = Box::leak(host(calls, ABI_VERSION, name));
        let (accepted, callbacks) = start(&library, api);
        assert!(accepted, "{name} refused the host");
        tick(&callbacks, 0, 0.0);
        draw(calls, &callbacks);
        assert_eq!(calls.slots(), first_frame, "{name}");

        if name == "hola" {
            // The script resumes on every frame and draws its banner again, until frame 300.
            let mut drawn = Vec::new();
            for frame in 1..=300 {
                calls.rect.store(0, Ordering::Relaxed);
                tick(&callbacks, frame, 1.0 / 60.0);
                draw(calls, &callbacks);
                drawn.push(calls.rect.load(Ordering::Relaxed));
            }
            assert_eq!(drawn[..299], [2; 299]);
            assert_eq!(drawn[299], 0, "the banner outlived the script");
        }
    }
}

#[test]
fn a_project_builds_from_inside_its_own_folder() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("Inside");
    jaxe_mod_sdk::new(&project, Kind::Tick).unwrap();
    for (from, path) in [(project.clone(), "."), (project.join("src"), "..")] {
        let out = Command::new(env!("CARGO_BIN_EXE_jaxe-mod"))
            .args(["build", path])
            .current_dir(&from)
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "build {path}: {errors}");
        let library = project.join("build/Inside.so");
        assert_eq!(jaxe_mod_sdk::check(&library), Ok(Api::Native), "{path}");
        std::fs::remove_file(library).unwrap();
    }
}

/// Every file and symbolic link under `dir`, with its contents or target.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = path.symlink_metadata().unwrap().file_type();
        if kind.is_dir() {
            all.extend(snapshot(&path));
        } else if kind.is_symlink() {
            let target = fs::read_link(&path).unwrap();
            all.insert(path, target.into_os_string().into_encoded_bytes());
        } else {
            all.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    all
}

#[test]
fn port_copies_an_original_and_ticks_its_entry_at_the_interval() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().join("Windows Mod");
    for (file, body) in [
        (
            "code/tick.cpp",
            "#include <jaxe_mod.hpp>\n#include \"../shared.hpp\"\n\
             void OnTick() { jaxe::log(GREETING); jaxe::log(jaxe::ini_path); }\n",
        ),
        ("shared.hpp", "#define GREETING \"tick\"\n"),
        (
            "dllmain.cpp",
            "#include <windows.h>\nBOOL APIENTRY DllMain(HMODULE, DWORD, LPVOID) { Sleep(5); }\n",
        ),
        ("build/generated.cpp", "#error build output\n"),
        (".git/hidden.cpp", "#error hidden\n"),
        ("notes.txt", "not a source\n"),
    ] {
        let path = original.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    std::os::unix::fs::symlink("code/tick.cpp", original.join("link.cpp")).unwrap();
    let before = snapshot(&original);
    let project = root.path().join("Ported");

    let port = jaxe_mod_sdk::port(&original, &project, Kind::Tick, None, Some(100)).unwrap();

    assert_eq!(
        port.copied,
        [Path::new("code/tick.cpp"), Path::new("shared.hpp")]
    );
    assert_eq!(port.reference, [Path::new("dllmain.cpp")]);
    let copies = snapshot(&project.join("src/original"));
    assert_eq!(
        copies.keys().collect::<Vec<_>>(),
        [
            &project.join("src/original/code/tick.cpp"),
            &project.join("src/original/shared.hpp")
        ]
    );
    assert!(project.join("reference/dllmain.cpp").is_file());
    let hints = port
        .hints
        .iter()
        .map(|h| (h.file.as_path(), h.line, h.word.as_str()));
    assert_eq!(
        hints.collect::<Vec<_>>(),
        [
            (Path::new("dllmain.cpp"), 2, "DllMain"),
            (Path::new("dllmain.cpp"), 2, "Sleep")
        ]
    );
    assert_eq!(snapshot(&original), before, "port changed the original");

    let library = open(
        &jaxe_mod_sdk::build(&project, "c++", &[])
            .unwrap()
            .library,
    );
    let calls = leak::<Calls>();
    let (accepted, callbacks) = start(&library, Box::leak(host(calls, ABI_VERSION, "Ported")));
    assert!(accepted);
    // OnTick runs on the first frame, then once 100 ms have passed.
    let mut logged = Vec::new();
    for (frame, elapsed) in [(0, 0.0), (1, 0.06), (2, 0.06)] {
        tick(&callbacks, frame, elapsed);
        logged.push(calls.log.lock().unwrap().len());
    }
    assert_eq!(logged, [2, 2, 4]);
    assert_eq!(calls.log.lock().unwrap()[..2], ["tick", "/mods/Ported.ini"]);

    // A Windows call left in: the host's RTLD_NOW could not open it, so it must not build.
    let leftover = "void Sleep(unsigned);\nvoid Nap() { Sleep(5); }\n";
    fs::write(project.join("src/original/code/nap.cpp"), leftover).unwrap();
    assert!(
        jaxe_mod_sdk::build(&project, "c++", &[]).is_err(),
        "built with Sleep unresolved"
    );

    let elsewhere = root.path().join("Refused");
    for (what, refused) in [
        (
            "inside the original",
            jaxe_mod_sdk::port(&original, &original.join("Inner"), Kind::Script, None, None),
        ),
        (
            "over an existing project",
            jaxe_mod_sdk::port(&original, &project, Kind::Script, None, None),
        ),
        (
            "with an entry that is not a function name",
            jaxe_mod_sdk::port(&original, &elsewhere, Kind::Script, Some("main();"), None),
        ),
        (
            "with an interval for a script",
            jaxe_mod_sdk::port(&original, &elsewhere, Kind::Script, None, Some(5)),
        ),
        (
            "with an interval over a minute",
            jaxe_mod_sdk::port(&original, &elsewhere, Kind::Tick, None, Some(60_001)),
        ),
    ] {
        assert!(refused.is_err(), "ported {what}");
    }
    assert!(!elsewhere.exists() && project.join("src/main.cpp").is_file());
    assert_eq!(
        snapshot(&original),
        before,
        "a refused port changed the original"
    );
}

fn compile(source: &str, out: &Path) {
    let mut cc = Command::new("c++")
        .args(["-shared", "-fPIC", "-x", "c++", "-", "-o"])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("a C++ compiler as c++");
    cc.stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    assert!(cc.wait().unwrap().success(), "{source}");
}

#[test]
fn check_refuses_what_the_host_would_not_start() {
    const ENTRY: &str = "extern \"C\" bool jaxe_mod_entry() { return true; }\n";
    const V2: &str = "extern \"C\" bool jaxe_mod_v2() { return true; }\n";
    let root = tempfile::tempdir().unwrap();
    let unique = format!(
        "{ENTRY}asm(\".pushsection .bss\\n.type shared_by_mods, @gnu_unique_object\\n\
         shared_by_mods: .zero 4\\n.size shared_by_mods, 4\\n.popsection\");\n"
    );
    let cases = [
        ("entry", ENTRY.to_owned(), Ok(Api::Native)),
        ("entry and v2", format!("{ENTRY}{V2}"), Ok(Api::Native)),
        ("v2", V2.to_owned(), Ok(Api::Legacy("jaxe_mod_v2"))),
        (
            "v1",
            "extern \"C\" bool jaxe_mod_v1() { return true; }\n".to_owned(),
            Ok(Api::Legacy("jaxe_mod_v1")),
        ),
        (
            "old runtime",
            "extern \"C\" int jaxe_mod_load_v1(void *) { return 1; }\n".to_owned(),
            Err(Refusal::OldEntry("jaxe_mod_load_v1")),
        ),
        (
            "hidden entry",
            "extern \"C\" __attribute__((visibility(\"hidden\"))) bool jaxe_mod_entry() { return true; }\n"
                .to_owned(),
            Err(Refusal::NoEntry),
        ),
        (
            "entry as data",
            "extern \"C\" { int jaxe_mod_entry = 1; }\n".to_owned(),
            Err(Refusal::EntryNotFunction("jaxe_mod_entry")),
        ),
        (
            "unique variable",
            unique,
            Err(Refusal::UniqueSymbols(vec!["shared_by_mods".to_owned()])),
        ),
    ];
    let paths = thread::scope(|scope| {
        let builds = cases.each_ref().map(|(name, source, _)| {
            let path = root.path().join(format!("{}.so", name.replace(' ', "-")));
            scope.spawn(move || {
                compile(source, &path);
                path
            })
        });
        builds.map(|build| build.join().unwrap())
    });
    for ((name, _, want), path) in cases.into_iter().zip(paths) {
        assert_eq!(jaxe_mod_sdk::check(&path), want, "{name}");
    }
    let text = root.path().join("text.so");
    fs::write(&text, "not a library").unwrap();
    assert_eq!(jaxe_mod_sdk::check(&text), Err(Refusal::NotSharedObject));
}
