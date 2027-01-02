//! Immutable, replaceable snapshot. New and repaired entries stay loose until repacked.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
use windows_sys::Win32::System::Memory::*;

const NAME: &str = "translations-v1.pack";
const HEADER: &[u8] = b"JAXEPK01";
const MAX: usize = 64 << 20;
type Key = [u8; 32];

// Build the initial snapshot from buffers already being read. No directory
// walk or synchronous full-cache rebuild on game startup/shutdown.
struct Writer {
    file: File,
    seen: std::collections::HashSet<Key>,
}
static WRITER: std::sync::OnceLock<std::sync::Mutex<Option<Writer>>> = std::sync::OnceLock::new();

pub(super) fn start(dir: &Path) {
    if let Ok(file) = start_file(dir) {
        let _ = WRITER.set(std::sync::Mutex::new(Some(Writer {
            file,
            seen: Default::default(),
        })));
    }
}

fn start_file(dir: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(NAME);
    let mut file = match File::create_new(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // A failed open can also mean another process is building the pack.
            // Exclude readers and writers and recheck the file before moving it.
            let mut old = OpenOptions::new()
                .read(true)
                .append(true)
                .share_mode(FILE_SHARE_DELETE)
                .open(&path)?;
            let len = old.metadata()?.len();
            if len == HEADER.len() as u64 {
                // A previous launch may have exited before translating anything.
                let mut header = [0; HEADER.len()];
                old.read_exact(&mut header)?;
                if header == HEADER {
                    return Ok(old);
                }
            } else if len > HEADER.len() as u64 {
                let Some(mut pack) = Pack::map(old.try_clone()?) else {
                    return Err(e);
                };
                if pack.index()? {
                    return Err(e);
                }
            }
            // Keep the original for recovery. Never truncate a linked file or
            // replace a good snapshot after a transient sharing/mapping error.
            let backup = dir.join(format!("{NAME}.{}.damaged", std::process::id()));
            if backup.try_exists()? {
                return Err(e);
            }
            std::fs::rename(&path, backup)?;
            tracing::warn!("shader cache: rebuilding an incomplete snapshot as shaders load");
            File::create_new(&path)?
        }
        Err(e) => return Err(e),
    };
    file.write_all(HEADER)?;
    Ok(file)
}

pub(super) fn remember(key: &Key, bytes: &[u8]) {
    let Some(writer) = WRITER.get() else { return };
    let Ok(mut guard) = writer.lock() else { return };
    let Some(w) = guard.as_mut() else { return };
    if bytes.len() > MAX || w.seen.len() >= 500_000 || !w.seen.insert(*key) {
        return;
    }
    let result = w
        .file
        .write_all(key)
        .and_then(|_| w.file.write_all(&(bytes.len() as u32).to_le_bytes()))
        .and_then(|_| w.file.write_all(bytes));
    if result.is_err() {
        *guard = None;
    }
}

pub(super) struct Pack {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    _file: File,
    len: usize,
    entries: HashMap<Key, std::ops::Range<usize>>,
}
// SAFETY: the retained handle excludes writers. A replacement gets a new file.
// Readers borrow immutable bytes only while this mapping remains alive.
unsafe impl Send for Pack {}
// SAFETY: same ownership as above, and the index is immutable after open.
unsafe impl Sync for Pack {}
impl Drop for Pack {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner of the view.
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

unsafe extern "C" {
    fn jaxe_cache_read(dest: *mut u8, src: *const u8, n: usize, status: *mut u32) -> i32;
}

impl Pack {
    fn read(&self, pos: usize, out: &mut [u8]) -> std::io::Result<()> {
        if pos > self.len || out.len() > self.len - pos {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let mut status = 0;
        // SAFETY: the retained mapping covers the checked range. Only the C
        // copy touches mapped bytes. The destination is separate and writable.
        let ok = unsafe {
            jaxe_cache_read(
                out.as_mut_ptr(),
                self.view.Value.cast::<u8>().add(pos),
                out.len(),
                &mut status,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::other(format!("shader pack I/O status {status:#010x}")));
        }
        Ok(())
    }

    #[cfg(test)]
    fn open(dir: &Path) -> Option<Self> {
        Self::try_open(dir).unwrap()
    }

    pub(super) fn try_open(dir: &Path) -> std::io::Result<Option<Self>> {
        let file = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(dir.join(NAME))
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if file.metadata()?.len() <= HEADER.len() as u64 {
            return Ok(None);
        }
        let mut pack = Self::map(file)
            .ok_or_else(|| std::io::Error::other("could not map existing shader pack"))?;
        Ok(pack.index()?.then_some(pack))
    }

    fn map(file: File) -> Option<Self> {
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        if len < HEADER.len() || len > isize::MAX as usize {
            return None;
        }
        // SAFETY: a valid file handle. The view retains the mapping after CloseHandle.
        let view = unsafe {
            let map = CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            );
            if map.is_null() {
                return None;
            }
            let ptr = MapViewOfFile(map, FILE_MAP_READ, 0, 0, len);
            CloseHandle(map);
            ptr
        };
        if view.Value.is_null() {
            return None;
        }
        Some(Self {
            view,
            _file: file,
            len,
            entries: HashMap::new(),
        })
    }

    // Structural damage permits rebuilding. A transient I/O failure must
    // leave the snapshot in place, including during an offline repack.
    fn index(&mut self) -> std::io::Result<bool> {
        let mut header = [0; HEADER.len()];
        self.read(0, &mut header)?;
        if self.len == HEADER.len() || &header != HEADER {
            return Ok(false);
        }
        let mut pos = HEADER.len();
        while pos < self.len {
            if self.len - pos < 36 {
                return Ok(false);
            }
            let mut record = [0; 36];
            self.read(pos, &mut record)?;
            let key: Key = record[..32].try_into().unwrap();
            let n = u32::from_le_bytes(record[32..].try_into().unwrap()) as usize;
            pos += 36;
            if !(36..=MAX).contains(&n)
                || n > self.len - pos
                || self.entries.len() >= 500_000
                || self.entries.insert(key, pos..pos + n).is_some()
            {
                return Ok(false);
            }
            pos += n;
        }
        Ok(true)
    }

    fn entry(&self, span: &std::ops::Range<usize>) -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; span.len()];
        self.read(span.start, &mut bytes)?;
        Ok(bytes)
    }

    pub(super) fn get(&self, key: &Key) -> Option<Vec<u8>> {
        let span = self.entries.get(key)?;
        self.entry(span).map_err(|e| {
            static WARN: std::sync::Once = std::sync::Once::new();
            WARN.call_once(|| tracing::warn!(error = %e, "shader pack read failed, trying loose cache"));
        }).ok()
    }
}

/// Close the optional first-run writer before replacing its snapshot.
fn close_writer() {
    if let Some(writer) = WRITER.get()
        && let Ok(mut guard) = writer.lock()
    {
        *guard = None;
    }
}

/// Compact complete, checksummed entries only. Retain the loose fallback.
pub fn pack_shaders(dir: &Path) -> anyhow::Result<usize> {
    let _ = jaxe_pipeline::Cache::open(dir.to_owned())?;
    close_writer();
    let tmp = dir.join(format!("{NAME}.{}.part", std::process::id()));
    let file = File::create_new(&tmp)?;
    let result = (|| {
        let mut out = BufWriter::new(file);
        out.write_all(HEADER)?;
        let mut included = std::collections::HashSet::new();
        let mut append = |key: &Key, data: &[u8]| -> anyhow::Result<()> {
            if !included.contains(key) && super::checked(key, data).is_some() {
                anyhow::ensure!(included.len() < 500_000, "too many translations");
                out.write_all(key)?;
                out.write_all(&(data.len() as u32).to_le_bytes())?;
                out.write_all(data)?;
                included.insert(*key);
            }
            Ok(())
        };
        for folder in std::fs::read_dir(dir)? {
            let folder = folder?;
            let prefix = folder.file_name();
            if prefix.len() != 2 || !folder.file_type()?.is_dir() {
                continue;
            }
            for item in std::fs::read_dir(folder.path())? {
                let item = item?;
                let name = item.file_name();
                if name.len() != 62
                    || !item.file_type()?.is_file()
                    || item.metadata()?.len() > MAX as u64
                {
                    continue;
                }
                let Ok(key) = blake3::Hash::from_hex(format!(
                    "{}{}",
                    prefix.to_string_lossy(),
                    name.to_string_lossy()
                )) else {
                    continue;
                };
                let data = std::fs::read(item.path())?;
                append(key.as_bytes(), &data)?;
            }
        }
        // A repair may produce a single loose entry. Preserve all remaining
        // valid mapped entries, giving newly repaired files precedence.
        if let Some(old) = Pack::try_open(dir)? {
            for (key, span) in &old.entries {
                append(key, &old.entry(span)?)?;
            }
        }
        let count = included.len();
        anyhow::ensure!(count > 0, "no valid translations");
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        std::fs::rename(&tmp, dir.join(NAME))?;
        Ok(count)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

#[test]
fn mapped_snapshot_round_trips_and_rejects_truncation() {
    let dir = std::env::temp_dir().join(format!("jaxe-pack-{}", std::process::id()));
    let key = blake3::hash(b"key");
    let name = key.to_hex().to_string();
    std::fs::create_dir_all(dir.join(&name[..2])).unwrap();
    let data = super::seal(key.as_bytes(), b"example");
    std::fs::write(dir.join(&name[..2]).join(&name[2..]), &data).unwrap();
    assert_eq!(pack_shaders(&dir).unwrap(), 1);
    let pack = Pack::open(&dir).unwrap();
    // Simulate clearing loose entries after making the first snapshot.
    std::fs::remove_file(dir.join(&name[..2]).join(&name[2..])).unwrap();
    let read = pack.get(key.as_bytes()).unwrap();
    let mut invalid = [0; 2];
    assert!(pack.read(pack.len - 1, &mut invalid).is_err());
    assert!(pack.read(usize::MAX, &mut invalid).is_err());
    assert_eq!(super::checked(key.as_bytes(), &read), Some(&b"example"[..]));
    assert!(super::checked(&[7; 32], &read).is_none());
    assert_eq!(pack_shaders(&dir).unwrap(), 1);
    assert_eq!(pack.get(key.as_bytes()).unwrap(), read);
    // Rebuilding just one other shader must preserve mapped-only entries.
    let other = blake3::hash(b"new");
    let path = other.to_hex().to_string();
    std::fs::create_dir_all(dir.join(&path[..2])).unwrap();
    std::fs::write(
        dir.join(&path[..2]).join(&path[2..]),
        super::seal(other.as_bytes(), b"newer"),
    )
    .unwrap();
    assert_eq!(pack_shaders(&dir).unwrap(), 2);
    let combined = Pack::open(&dir).unwrap();
    assert_eq!(combined.get(key.as_bytes()).unwrap(), read);
    assert!(combined.get(other.as_bytes()).is_some());
    drop(combined);
    std::fs::write(dir.join(NAME), HEADER).unwrap();
    assert!(Pack::open(&dir).is_none());
    drop(start_file(&dir).unwrap());
    assert_eq!(std::fs::read(dir.join(NAME)).unwrap(), HEADER);
    std::fs::write(dir.join(NAME), b"JAXEPK01broken").unwrap();
    assert!(Pack::open(&dir).is_none());
    let mut writer = start_file(&dir).unwrap();
    writer.write_all(key.as_bytes()).unwrap();
    writer.write_all(&(data.len() as u32).to_le_bytes()).unwrap();
    writer.write_all(&data).unwrap();
    // Neither a live writer nor a valid snapshot may be displaced.
    assert!(start_file(&dir).is_err());
    drop(writer);
    assert!(start_file(&dir).is_err());
    let recovered = Pack::open(&dir).unwrap();
    assert_eq!(recovered.get(key.as_bytes()).unwrap(), data);
    drop(recovered);
    drop(pack);
    std::fs::remove_dir_all(dir).unwrap();
}
