//! Optional local radio. Only the title thread touches station objects. The
//! worker receives a selection with a short lease, never a guest pointer.
mod audio;
pub(crate) mod logos;
mod wheel;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

const MAX_STATIONS: usize = 6;
const MAX_TRACKS: usize = 4096;

struct Station {
    name: String,
    tracks: Vec<PathBuf>,
}

fn files(dir: &Path) -> Vec<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let Ok(meta) = dir.symlink_metadata() else {
        return vec![];
    };
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return vec![];
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then(|| e.path())
        })
        .collect();
    entries.sort();
    entries
}

fn stations(root: &Path) -> Vec<Station> {
    let entries = files(root);
    let mut result = Vec::new();
    for dir in
        std::iter::once(root).chain(entries.iter().filter(|p| p.is_dir()).map(PathBuf::as_path))
    {
        let paths = if dir == root { &entries } else { &files(dir) };
        let tracks: Vec<_> = paths
            .iter()
            .filter(|path| {
                path.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| {
                        ["mp3", "ogg", "flac", "wav"]
                            .iter()
                            .any(|e| ext.eq_ignore_ascii_case(e))
                    })
                    && path.is_file()
            })
            .take(MAX_TRACKS)
            .cloned()
            .collect();
        if tracks.is_empty() {
            continue;
        }
        let name = if dir == root {
            "Jaxe Radio".into()
        } else {
            display(&dir.file_name().unwrap_or_default().to_string_lossy(), 32)
        };
        if !name.is_empty() {
            result.push(Station { name, tracks });
        }
        if result.len() == MAX_STATIONS {
            break;
        }
    }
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

// The low byte holds the 1-based selection. An incrementing heartbeat
// silences a stale selection on load screens and when the title stops ticking.
static SIGNAL: AtomicU32 = AtomicU32::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

fn select(number: u32) {
    let next = SIGNAL.load(Ordering::Relaxed).wrapping_add(256) & !255;
    SIGNAL.store(next | number, Ordering::Release);
}

struct Lease {
    signal: u32,
    refreshed: Instant,
}
impl Lease {
    fn selected(&mut self, now: Instant, signal: u32) -> Option<usize> {
        if self.signal != signal {
            self.signal = signal;
            self.refreshed = now;
        }
        if now.duration_since(self.refreshed) > Duration::from_millis(500) {
            return None;
        }
        (signal as u8 as usize).checked_sub(1)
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
    let bin = exe.parent()?;
    if std::env::var("JAXE_NO_MODS").as_deref() != Ok("1")
        && (bin.join("plugins/gta6-custom-radio.asi").exists()
            || bin.join("mods/zSpotifyRadioTrial.dll").exists())
    {
        tracing::warn!("local radio: disable mods before using another radio implementation");
        return None;
    }
    let root = if bin
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
    {
        bin.parent()?
    } else {
        bin
    };
    let playlists = stations(&root.join("Music"));
    if playlists.is_empty() {
        tracing::warn!("local radio: no tracks in Music or its station folders");
        return None;
    }
    let gain = std::env::var("JAXE_RADIO_VOLUME")
        .ok()
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(35)
        .min(100);
    let labels = playlists.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    if !logos::prepare(title_dir, labels.len()) {
        tracing::warn!("local radio: unsupported UI archive, disabled");
        return None;
    }
    let worker = std::thread::Builder::new()
        .name("Jaxe radio".into())
        .spawn(move || audio::run(playlists, gain))
        .ok()
        .map(Session)?;
    // SAFETY: the caller holds the title before startup.
    if !unsafe { wheel::install(layout, base, size, &labels) } {
        tracing::warn!("local radio: incompatible station hooks, disabled");
        return None;
    }
    tracing::info!(stations = labels.len(), "local radio: installed");
    Some(worker)
}

#[cfg(test)]
mod tests;
