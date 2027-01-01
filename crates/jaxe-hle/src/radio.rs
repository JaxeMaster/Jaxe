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

// Scan once on the playback worker. Match the launcher's ordinal path order,
// skipping junctions and links at every depth, including the root.
fn tracks(root: &Path) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    let mut pending = vec![root.to_owned()];
    let mut result = Vec::new();
    while let Some(dir) = pending.pop() {
        if !dir
            .symlink_metadata()
            .is_ok_and(|m| ordinary(&m) && m.is_dir())
        {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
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
                && path
                    .extension()
                    .is_some_and(|ext| FORMATS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
            {
                result.push(path);
            }
        }
    }
    result.sort_unstable_by(|a, b| a.as_os_str().encode_wide().cmp(b.as_os_str().encode_wide()));
    result
}

fn display(value: &str, limit: usize) -> String {
    value
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '~' | '<' | '>'))
        .take(limit)
        .collect()
}

// The low bit holds the local selection. An incrementing heartbeat
// silences a stale selection on load screens and when the title stops ticking.
static SIGNAL: AtomicU32 = AtomicU32::new(0);
// Wheel construction is one-shot. A slow scan still in progress must not
// permanently hide the station. Suppress it only for a known-empty library.
static SCAN_EMPTY: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

fn select(local: bool) {
    let next = SIGNAL.load(Ordering::Relaxed).wrapping_add(2) & !1;
    SIGNAL.store(next | u32::from(local), Ordering::Release);
}

struct Lease {
    signal: u32,
    refreshed: Instant,
}
impl Lease {
    fn selected(&mut self, now: Instant, signal: u32) -> bool {
        if self.signal != signal {
            self.signal = signal;
            self.refreshed = now;
        }
        signal & 1 != 0 && now.duration_since(self.refreshed) <= Duration::from_millis(500)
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
    tracing::info!("local radio: installed");
    Some(worker)
}

#[cfg(test)]
mod tests;
