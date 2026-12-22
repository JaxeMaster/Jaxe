//! ABI v1.6 session calls: ending the title, freeing a canvas outside a pass, and the title's paths.

use std::path::Path;
use std::sync::atomic::Ordering;

use jaxe_mod::session::SessionApi;
use jaxe_win32::fs::{ResolveMode, host_to_win_path, resolve_path};

use super::{Utf8, caller, mod_ctx};

/// The longest path the title can name.
const MAX_PATH_BYTES: usize = 32_767;

pub(super) fn api(ctx: usize) -> SessionApi {
    SessionApi { ctx, request_exit, canvas_release, to_title_path, to_host_path }
}

unsafe extern "C" fn request_exit(ctx: usize) -> bool {
    let Some(c) = (unsafe { caller(ctx) }) else {
        return false;
    };
    let Some(exit_game) = c.session.services.exit_game else {
        return false;
    };
    // Not from `jaxe_mod_entry`: the title has not started.
    if !c.calls.active() {
        return false;
    }
    if jaxe_win32::psm::ending() || c.session.exit_requested.swap(true, Ordering::AcqRel) {
        return true;
    }
    tracing::info!(mod_id = %c.identity.id, "mods: a mod asked to exit the title");
    // The caller may hold its own locks, and the exit saves settings first.
    let started = std::thread::Builder::new()
        .name("mod-exit".into())
        .spawn(move || exit_game("Exit Game asked by a mod"))
        .is_ok();
    if !started {
        c.session.exit_requested.store(false, Ordering::Release);
    }
    started
}

unsafe extern "C" fn canvas_release(ctx: usize, id: u32) -> bool {
    let Some(c) = (unsafe { caller(ctx) }) else {
        return false;
    };
    c.session.canvases.release(c.owner(), id)
}

unsafe extern "C" fn to_title_path(ctx: usize, host_path: Utf8, out: *mut u8, cap: usize) -> usize {
    if unsafe { mod_ctx(ctx) }.is_none() {
        return 0;
    }
    let Some(path) = (unsafe { host_path.text(MAX_PATH_BYTES) }).filter(|p| p.starts_with('/')) else {
        return 0;
    };
    unsafe { put_path(&host_to_win_path(Path::new(path)), out, cap) }
}

unsafe extern "C" fn to_host_path(ctx: usize, title_path: Utf8, out: *mut u8, cap: usize) -> usize {
    if unsafe { mod_ctx(ctx) }.is_none() {
        return 0;
    }
    let Some(path) = (unsafe { title_path.text(MAX_PATH_BYTES) }).filter(|p| names_a_drive(p)) else {
        return 0;
    };
    let Ok(host) = resolve_path(path, ResolveMode::Existing) else {
        return 0;
    };
    host.to_str().map_or(0, |host| unsafe { put_path(host, out, cap) })
}

/// `X:\...` or `X:/...`, after any `\\?\`, `\??\` or `\\.\` prefix.
fn names_a_drive(path: &str) -> bool {
    let path = [r"\\?\", r"\??\", r"\\.\"].iter().find_map(|p| path.strip_prefix(p)).unwrap_or(path);
    matches!(path.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic())
}

/// Writes as much of `text` as fits with a NUL; the full length either way.
unsafe fn put_path(text: &str, out: *mut u8, cap: usize) -> usize {
    if !out.is_null() && cap > 0 {
        let n = text.len().min(cap - 1);
        // SAFETY: the caller lends `cap` writable bytes at `out`.
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), out, n);
            out.add(n).write(0);
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use jaxe_mod::{Host, HostApi, ModCallbacks};

    use super::*;
    use crate::mods::tests::discovered;
    use crate::mods::{Entry, HostServices, InitEnv, Loaded, input};

    fn env(dir: &Path, services: HostServices) -> InitEnv<'_> {
        InitEnv::new(dir, 0x10000, 0x1000, 0, services, input::InputState::new())
    }

    unsafe extern "C" fn accept(_: *const HostApi, _: *mut ModCallbacks) -> bool {
        true
    }

    fn session_of(loaded: &Loaded) -> SessionApi {
        loaded._host_api.0.session
    }

    #[test]
    fn mods_see_the_title_folder_absolute_and_empty_offline_or_when_not_utf8() {
        static SEEN: Mutex<Option<String>> = Mutex::new(None);
        unsafe extern "C" fn entry(host: *const HostApi, _: *mut ModCallbacks) -> bool {
            let host = unsafe { Host::from_raw(host) }.unwrap();
            *SEEN.lock().unwrap() = Some(host.title_dir().to_owned());
            true
        }

        let dir = tempfile::tempdir().unwrap();
        let title = dir.path().to_str().unwrap();
        let cases: [(&str, Option<&Path>, &str); 3] = [
            ("offline", None, ""),
            ("the title's folder", Some(dir.path()), title),
            ("not UTF-8", Some(Path::new(OsStr::from_bytes(b"/title/\xff"))), ""),
        ];
        for (name, title_dir, want) in cases {
            let mut env = env(dir.path(), HostServices::noop());
            if let Some(title_dir) = title_dir {
                env.set_title_dir(title_dir);
            }
            let _loaded = env.init(&discovered("paths", &dir.path().join("paths")), Entry::Native(entry)).unwrap();
            assert_eq!(SEEN.lock().unwrap().take().as_deref(), Some(want), "{name}");
        }
    }

    #[test]
    fn an_exit_runs_once_from_a_live_mod_and_never_from_its_entry_or_without_a_host_exit() {
        static RAN: Mutex<Option<mpsc::Sender<&'static str>>> = Mutex::new(None);
        static API: Mutex<Option<SessionApi>> = Mutex::new(None);
        static AT_ENTRY: AtomicBool = AtomicBool::new(true);
        static FROM_TICK: Mutex<Vec<bool>> = Mutex::new(Vec::new());

        fn exit_game(reason: &'static str) {
            RAN.lock().unwrap().as_ref().unwrap().send(reason).unwrap();
        }
        unsafe extern "C" fn tick(_: usize, _: u32, _: f64, _: bool) {
            let api = API.lock().unwrap().unwrap();
            for _ in 0..2 {
                let accepted = unsafe { (api.request_exit)(api.ctx) };
                FROM_TICK.lock().unwrap().push(accepted);
            }
        }
        unsafe extern "C" fn entry(host: *const HostApi, cb: *mut ModCallbacks) -> bool {
            let api = unsafe { (*host).session };
            AT_ENTRY.store(unsafe { (api.request_exit)(api.ctx) }, Ordering::Relaxed);
            *API.lock().unwrap() = Some(api);
            unsafe { (*cb).tick = Some(tick) };
            true
        }

        let (tx, rx) = mpsc::channel();
        *RAN.lock().unwrap() = Some(tx);
        let dir = tempfile::tempdir().unwrap();
        let with_exit = HostServices { exit_game: Some(exit_game), ..HostServices::noop() };
        let cases = [("a host exit", with_exit, true, 1), ("no host exit", HostServices::noop(), false, 0)];
        for (name, services, accepted, runs) in cases {
            FROM_TICK.lock().unwrap().clear();
            let mut env = env(dir.path(), services);
            let loaded = env.init(&discovered("leaver", &dir.path().join("leaver")), Entry::Native(entry)).unwrap();
            let runtime = env.finish(vec![loaded], false, |_| Ok(())).unwrap();
            runtime.run_tick(1, true);
            assert!(!AT_ENTRY.load(Ordering::Relaxed), "{name}: from the entry");
            assert_eq!(*FROM_TICK.lock().unwrap(), [accepted; 2], "{name}");
            if runs == 1 {
                assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok("Exit Game asked by a mod"), "{name}");
            }
            assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "{name}: ran more than {runs} times");
            runtime.shutdown(false);
        }
    }

    #[test]
    fn title_paths_name_the_drive_a_host_path_is_on_and_resolve_back_to_the_file() {
        let mounted = tempfile::tempdir().unwrap();
        std::fs::create_dir(mounted.path().join("Data")).unwrap();
        let file = mounted.path().join("Data").join("File.bin");
        std::fs::write(&file, b"x").unwrap();
        let letter = jaxe_win32::fs::mount(mounted.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let mut env = env(dir.path(), HostServices::noop());
        let loaded = env.init(&discovered("paths", &dir.path().join("paths")), Entry::Native(accept)).unwrap();
        let api = session_of(&loaded);
        let call = |f: unsafe extern "C" fn(usize, Utf8, *mut u8, usize) -> usize, path: &str| {
            let mut out = [0u8; 512];
            let len = unsafe { f(api.ctx, Utf8::new(path), out.as_mut_ptr(), out.len()) };
            String::from_utf8(out[..len].to_vec()).unwrap()
        };

        let outside_file = outside.path().join("a.txt");
        let outside_title = format!("Z:{}", outside_file.to_str().unwrap().replace('/', "\\"));
        let cases = [
            ("on a mounted drive", file.to_str().unwrap(), format!("{letter}:\\Data\\File.bin")),
            ("the drive's root", mounted.path().to_str().unwrap(), format!("{letter}:\\")),
            ("elsewhere", outside_file.to_str().unwrap(), outside_title),
        ];
        for (name, host, title) in cases {
            assert_eq!(call(api.to_title_path, host), title, "{name}");
        }
        let lower = format!("{letter}:\\data\\FILE.BIN");
        assert_eq!(call(api.to_host_path, &lower), file.to_str().unwrap(), "any case");
        assert_eq!(call(api.to_host_path, &format!("\\\\?\\{lower}")), file.to_str().unwrap(), "a \\\\?\\ prefix");
        jaxe_win32::fs::unmount(letter);
    }

    #[test]
    fn a_path_is_cut_to_the_buffer_and_its_full_length_returned() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env(dir.path(), HostServices::noop());
        let loaded = env.init(&discovered("paths", &dir.path().join("paths")), Entry::Native(accept)).unwrap();
        let api = session_of(&loaded);
        // "Z:\ab": 5 bytes.
        let cases: [(&str, bool, usize, &[u8]); 6] = [
            ("no buffer", false, 8, b""),
            ("no room", true, 0, b""),
            ("room for the NUL", true, 1, b"\0"),
            ("cut", true, 3, b"Z:\0"),
            ("exact", true, 6, b"Z:\\ab\0"),
            ("roomy", true, 8, b"Z:\\ab\0"),
        ];
        for (name, has_out, cap, want) in cases {
            let mut out = [0xAAu8; 8];
            let ptr = if has_out { out.as_mut_ptr() } else { std::ptr::null_mut() };
            let len = unsafe { (api.to_title_path)(api.ctx, Utf8::new("/ab"), ptr, cap) };
            assert_eq!(len, 5, "{name}");
            assert_eq!(&out[..want.len()], want, "{name}");
            assert!(out[want.len()..].iter().all(|&b| b == 0xAA), "{name}: wrote past the NUL");
        }
    }

    #[test]
    fn empty_relative_invalid_and_missing_paths_give_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = env(dir.path(), HostServices::noop());
        let loaded = env.init(&discovered("paths", &dir.path().join("paths")), Entry::Native(accept)).unwrap();
        let api = session_of(&loaded);
        let missing = format!("Z:{}\\missing", dir.path().to_str().unwrap().replace('/', "\\"));
        let bad = [0xFFu8, b'a'];
        let to_title = api.to_title_path;
        let to_host = api.to_host_path;
        let cases = [
            ("empty host", to_title, Utf8::empty()),
            ("relative host", to_title, Utf8::new("a/b")),
            ("no bytes", to_title, Utf8 { data: std::ptr::null(), len: 3 }),
            ("not UTF-8", to_title, Utf8 { data: bad.as_ptr(), len: bad.len() }),
            ("empty title", to_host, Utf8::empty()),
            ("relative title", to_host, Utf8::new("data\\file")),
            ("drive-relative title", to_host, Utf8::new("Z:tmp")),
            ("rooted without a drive", to_host, Utf8::new("\\tmp")),
            ("not UTF-8 title", to_host, Utf8 { data: bad.as_ptr(), len: bad.len() }),
            ("missing", to_host, Utf8::new(&missing)),
        ];
        for (name, f, path) in cases {
            let mut out = [0u8; 64];
            assert_eq!(unsafe { f(api.ctx, path, out.as_mut_ptr(), out.len()) }, 0, "{name}");
        }
    }
}
