//! Optional local radio. Only the title thread touches station objects. The
//! worker receives a selection with a short lease, never a guest pointer.
mod audio;
pub(crate) mod logos;
mod wheel;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

const STATION: &str = "Self Radio";
const FORMATS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "wav", "m4a", "aac", "aiff", "aif", "mp2",
];

fn package_dir(exe: &Path) -> Option<&Path> {
    let dir = exe.parent()?;
    let bin = if dir.file_name()?.eq_ignore_ascii_case("radv")
        && dir.parent()?.file_name()?.eq_ignore_ascii_case("bin")
    {
        dir.parent()?
    } else {
        dir
    };
    Some(if bin.file_name()?.eq_ignore_ascii_case("bin") {
        bin.parent()?
    } else {
        bin
    })
}

fn ordinary(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

// Read the stored path only. Never ask the shell to search for a missing
// target, show UI or run the shortcut. Each link is read on the scan worker.
fn shortcut_folder(path: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::{Interface, PCWSTR};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: constructed only after successful initialization here.
            unsafe { CoUninitialize() };
        }
    }

    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut raw = vec![0u16; 32768];
    // SAFETY: all COM objects stay on this thread and drop before Com. Paths
    // are NUL-terminated, and GetPath receives the complete output buffer.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _com = Com;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        persist.Load(PCWSTR(file.as_ptr()), STGM_READ).ok()?;
        link.GetPath(&mut raw, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    let raw = &raw[..raw.iter().position(|&v| v == 0)?];
    let [letter, 58, 92, _, ..] = raw else {
        return None;
    };
    if !u8::try_from(*letter).ok()?.is_ascii_alphabetic() {
        return None;
    }
    let drive = [*letter, 58, 92, 0];
    // SAFETY: drive is a NUL-terminated drive root. Fixed or removable only.
    if !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3) {
        return None;
    }
    let target = PathBuf::from(OsString::from_wide(raw));
    if target
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        || target.parent().is_none()
        || !target.ancestors().all(|dir| {
            dir.symlink_metadata()
                .is_ok_and(|m| ordinary(&m) && m.is_dir())
        })
    {
        return None;
    }
    Some(target)
}

// Music first, then its folder shortcuts by ordinal name. Within each
// source keep ordinal relative order, including for overlapping albums.
fn tracks(root: &Path) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    let mut paths = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut links = Vec::new();
    let mut next = Some(root.to_owned());
    while let Some(source) = next {
        let primary = source == root;
        let start = paths.len();
        let mut pending = vec![source];
        while let Some(dir) = pending.pop() {
            if !dir
                .symlink_metadata()
                .is_ok_and(|m| ordinary(&m) && m.is_dir())
                || !visited.insert(dir.to_string_lossy().to_lowercase())
            {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if STOP.load(Ordering::Relaxed) {
                    return Vec::new();
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !ordinary(&meta) {
                    continue;
                }
                let path = entry.path();
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file()
                    && let Some(ext) = path.extension()
                {
                    if FORMATS.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
                        paths.push(path);
                    } else if dir == root && ext.eq_ignore_ascii_case("lnk") {
                        links.push(path);
                    }
                }
            }
        }
        paths[start..]
            .sort_unstable_by(|a, b| a.as_os_str().encode_wide().cmp(b.as_os_str().encode_wide()));
        if primary {
            links.sort_unstable_by(|a, b| {
                b.as_os_str().encode_wide().cmp(a.as_os_str().encode_wide())
            });
        }
        next = std::iter::from_fn(|| links.pop()).find_map(|file| shortcut_folder(&file));
    }
    paths
}

fn display(value: &str, limit: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '~' | '<' | '>'))
        .take(limit)
        .collect()
}

// Two low bytes carry volume and signed pan. An incrementing heartbeat
// silences a stale selection on load screens and when the title stops ticking.
static SIGNAL: AtomicU32 = AtomicU32::new(0);
// Wheel construction is one-shot. A slow scan still in progress must not
// permanently hide the station. Suppress it only for a known-empty library.
static SCAN_EMPTY: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

const CABIN: u8 = u8::MAX;

fn volume(location: crate::mousehook::RadioLocation) -> u8 {
    use crate::mousehook::RadioLocation::*;
    match location {
        Silent => 0,
        Cabin => CABIN,
        Outside { metres, .. } => {
            // Half volume beside the door, fading smoothly to silence at 25 m.
            let x = ((metres - 2.) / 23.).clamp(0., 1.);
            (128. * (1. - x * x * (3. - 2. * x))).round() as u8
        }
    }
}

fn select(location: crate::mousehook::RadioLocation) {
    let pan = match location {
        crate::mousehook::RadioLocation::Outside { pan, .. } => (pan * 127.).round() as i8,
        _ => 0,
    };
    let next = SIGNAL.load(Ordering::Relaxed).wrapping_add(1 << 16) & !0xffff;
    SIGNAL.store(
        next | (u32::from(pan as u8) << 8) | u32::from(volume(location)),
        Ordering::Release,
    );
}

struct Lease {
    signal: u32,
    refreshed: Instant,
}
impl Lease {
    fn level(&mut self, now: Instant, signal: u32) -> u8 {
        if self.signal != signal {
            self.signal = signal;
            self.refreshed = now;
        }
        if now.duration_since(self.refreshed) <= Duration::from_millis(500) {
            signal as u8
        } else {
            0
        }
    }
}

/// Keeps playback scoped to the lifetime of the running title.
pub struct Session(std::thread::JoinHandle<()>);
impl Drop for Session {
    fn drop(&mut self) {
        STOP.store(true, Ordering::Release);
        self.0.thread().unpark();
    }
}

/// # Safety
/// Called once with the complete mapped title before any title thread starts.
pub unsafe fn install(hash: &str, base: usize, size: usize, title_dir: &Path) -> Option<Session> {
    if std::env::var("JAXE_LOCAL_RADIO").as_deref() != Ok("1") || crate::benchfly::on() {
        return None;
    }
    let layout = jaxe_game::hooks::hooks(hash)?.radio?;
    let exe = std::env::current_exe().ok()?;
    let root = package_dir(&exe)?;
    let bin = if exe.parent()? == root {
        root
    } else {
        &root.join("bin")
    };
    // VISE can load its plugin even when the regular mods folder is disabled.
    let other_radio =
        bin.join("vise_core.dll").is_file() && bin.join("plugins/gta6-custom-radio.asi").is_file();
    if other_radio
        || (std::env::var("JAXE_NO_MODS").as_deref() != Ok("1")
            && [root, bin]
                .iter()
                .any(|dir| dir.join("mods/zSpotifyRadioTrial.dll").exists()))
    {
        tracing::warn!("local radio: disable other radio add-ons first");
        return None;
    }
    let music = root.join("Music");
    if !music
        .symlink_metadata()
        .is_ok_and(|m| ordinary(&m) && m.is_dir())
    {
        tracing::warn!("local radio: no Music folder");
        return None;
    }
    let gain = std::env::var("JAXE_RADIO_VOLUME")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(35)
        .min(100);
    if !logos::prepare(title_dir) {
        tracing::warn!("local radio: unsupported UI archive, disabled");
        return None;
    }
    let worker = std::thread::Builder::new()
        .name("Self Radio".into())
        .spawn(move || {
            let paths = tracks(&music);
            if paths.is_empty() {
                SCAN_EMPTY.store(true, Ordering::Release);
                tracing::warn!("local radio: no tracks in Music");
                return;
            }
            tracing::info!(tracks = paths.len(), "local radio: playlist ready");
            audio::run(paths, gain)
        })
        .ok()
        .map(Session)?;
    // SAFETY: the caller holds the title before startup.
    if !unsafe { wheel::install(layout, base, size) } {
        tracing::warn!("local radio: incompatible station hooks, disabled");
        return None;
    }
    // Subscribe to the same viewport snapshots used by the camera controls.
    jaxe_gpu::dlssfg::watch_drive();
    tracing::info!("local radio: installed");
    Some(worker)
}

#[cfg(test)]
mod tests;
