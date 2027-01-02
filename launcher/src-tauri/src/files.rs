//! Files and folders: whole-file writes, checks, copies, zips. Parts are after `fetch.rs` and `update.rs` of the vicity
//! launcher (GPL-3.0-or-later).

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// A name no other part of this program uses at the moment.
fn unique() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Another program has the file open: ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
pub fn is_busy(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Tries again for a second while another program (a virus scanner, an editor) has the file.
pub fn patiently<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match act() {
            Err(e) if is_busy(&e) && start.elapsed() < Duration::from_secs(1) => {
                sleep(Duration::from_millis(50))
            }
            result => return result,
        }
    }
}

/// Writes a whole file in one step: a crash or a full drive leaves the old one. Makes the folder.
pub fn write_whole(path: &Path, content: &[u8]) -> io::Result<()> {
    write_then(path, content, |temp| patiently(|| fs::rename(temp, path)))
}

/// The same for a file that must not be there yet: fails with `AlreadyExists` when it is.
pub fn write_new(path: &Path, content: &[u8]) -> io::Result<()> {
    write_then(path, content, |temp| patiently(|| move_new(temp, path)))
}

/// Writes a whole file beside `path`, and leaves it to `place` to put that in its place.
pub fn write_then(
    path: &Path,
    content: &[u8],
    place: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let temp = folder.join(format!(".{}.tmp", unique()));
    let result = (|| {
        let mut file = File::create(&temp)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        place(&temp)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// The SHA-256 in upper case, as `Get-FileHash` writes it.
pub fn sha256(path: &Path) -> io::Result<String> {
    sha256_while(path, &|| true)
}

/// What the `_while` functions say when they were told to stop.
fn stopped() -> io::Error {
    io::Error::other("stopped")
}

/// The same for a large file: ends with an error once `go_on` says no.
pub fn sha256_while(path: &Path, go_on: &dyn Fn() -> bool) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 << 10];
    loop {
        if !go_on() {
            return Err(stopped());
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02X}")).collect())
}

/// Copies up to one byte more than `most`, which tells the caller that there is more, and says how many it copied. Ends
/// with an error once `go_on` says no.
pub fn copy_while(
    from: impl Read,
    to: &mut impl Write,
    most: u64,
    go_on: &dyn Fn() -> bool,
) -> io::Result<u64> {
    let mut from = from.take(most.saturating_add(1));
    let mut copied = 0;
    loop {
        if !go_on() {
            return Err(stopped());
        }
        // A piece at a time, so that a large file can be stopped too.
        match io::copy(&mut (&mut from).take(1 << 20), to)? {
            0 => return Ok(copied),
            piece => copied += piece,
        }
    }
}

/// A folder under the system's temporary one, removed with its content when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> io::Result<Self> {
        Self::inside(&std::env::temp_dir(), name)
    }

    /// In a folder of choice, so that what is made in it can be moved into place on the same drive.
    pub fn inside(folder: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        loop {
            let path = folder.join(format!("jaxe-{name}-{}", unique()));
            match fs::create_dir(&path) {
                // Left by an earlier program that Windows had given the same number.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                result => return result.map(|()| Self(path)),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether the path itself is a link or a junction, which is never followed when deleting or moving.
pub fn is_link(path: &Path) -> bool {
    // On Windows this is also true for junctions, and not for files that a cloud folder keeps online.
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Copies what is in `from` into `to`, over files that are there: `Copy-Item -Recurse -Force`. Links are followed.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            patiently(|| fs::copy(entry.path(), &target))?;
        }
    }
    Ok(())
}

/// Native copies and renames keep NTFS streams. Carry the download marker explicitly
/// when staging a byte copy or extracting an archive into new files.
#[cfg(windows)]
pub struct DownloadMarker(Option<Vec<u8>>);

#[cfg(windows)]
impl DownloadMarker {
    fn stream(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(":Zone.Identifier");
        name.into()
    }

    pub fn read(path: &Path) -> io::Result<Self> {
        let file = match File::open(Self::stream(path)) {
            Ok(file) => file,
            // A missing stream or a filesystem without stream names.
            Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(123) => {
                return Ok(Self(None));
            }
            Err(e) => return Err(e),
        };
        // Do not multiply an unbounded stream across every file of a zip.
        const LIMIT: u64 = 64 * 1024;
        let mut bytes = Vec::new();
        if file.take(LIMIT + 1).read_to_end(&mut bytes)? as u64 > LIMIT {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(Self(Some(bytes)))
    }

    pub fn apply(&self, path: &Path) -> io::Result<()> {
        if let Some(bytes) = &self.0 {
            File::create_new(Self::stream(path))?.write_all(bytes)?;
        }
        Ok(())
    }
}

/// The path of a zip's entry inside the folder it is unpacked to. `None` for one that would leave it, and for names
/// Windows gives another meaning.
pub fn entry_path(name: &str) -> Option<PathBuf> {
    let name = name.trim_end_matches(['/', '\\']);
    let plain = |part: &str| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or(part)
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c));
        !device
            && !matches!(part, "" | "." | "..")
            && !part.ends_with(['.', ' '])
            && !part.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c))
    };
    name.split(['/', '\\'])
        .all(plain)
        .then(|| name.split(['/', '\\']).collect())
}

/// Characters that show nothing but change how the text around them is laid out or read.
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{ffa0}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// Whether a part of `path` below `root` is a link, which would lead a write out of `root`.
pub fn passes_link(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .take_while(|p| *p != root && p.starts_with(root))
        .any(is_link)
}

/// Moves a file to `to`, all at once, and fails with `AlreadyExists` when there is one.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
        // As the standard library does it: this form has no limit of 260 characters.
        let wide = |p: &Path| {
            let p = std::path::absolute(p)?;
            let plain = !p.as_os_str().to_string_lossy().starts_with(r"\\");
            let long = if plain { r"\\?\" } else { "" };
            let text = long.encode_utf16().chain(p.as_os_str().encode_wide());
            io::Result::Ok(text.chain([0]).collect::<Vec<_>>())
        };
        let (from, to) = (wide(from)?, wide(to)?);
        // SAFETY: both are zero-terminated and outlive the call.
        let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
        match moved {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
    #[cfg(not(windows))]
    {
        fs::hard_link(from, to)?;
        fs::remove_file(from)
    }
}

/// Unpacks a zip into `to`. Refuses the whole zip for an entry outside the folder or a link, and once it has more than
/// `limit` bytes. Writes through no link that is already in the folder.
pub fn unzip(zip: &Path, to: &Path, limit: u64) -> io::Result<()> {
    unzip_while(zip, to, limit, &|| true)
}

/// The same, which ends with an error once `go_on` says no.
pub fn unzip_while(zip: &Path, to: &Path, limit: u64, go_on: &dyn Fn() -> bool) -> io::Result<()> {
    unpack_entries(zip, to, limit, go_on, |_| Ok(()), |file| File::create(file))
}

/// A release uses a fresh staging directory. Retain the checked parents
/// for each entry, through the write and the Windows download marker.
pub(crate) fn unzip_fresh<T>(
    zip: &Path,
    to: &Path,
    limit: u64,
    retain: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<()> {
    unpack_entries(zip, to, limit, &|| true, retain, |file| {
        File::create_new(file)
    })
}

fn unpack_entries<T>(
    zip: &Path,
    to: &Path,
    limit: u64,
    go_on: &dyn Fn() -> bool,
    retain: impl Fn(&Path) -> io::Result<T>,
    open: impl Fn(&Path) -> io::Result<File>,
) -> io::Result<()> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let mut archive = zip::ZipArchive::new(File::open(zip)?).map_err(io::Error::other)?;
    if has_name_twice(zip, &archive)? {
        return Err(bad("the zip has two files with the same name"));
    }
    let mut paths = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(io::Error::other)?;
        let path = entry_path(entry.name()).filter(|_| !entry.is_symlink());
        paths.push(path.ok_or_else(|| bad("the zip has a name that is not allowed"))?);
    }
    #[cfg(windows)]
    let marker = DownloadMarker::read(zip)?;
    let mut left = limit;
    for (i, path) in paths.iter().enumerate() {
        let mut entry = archive.by_index(i).map_err(io::Error::other)?;
        let path = to.join(path);
        let _held = retain(&path)?;
        if passes_link(to, &path) {
            return Err(bad("a link is in the way"));
        }
        if entry.is_dir() {
            fs::create_dir_all(&path)?;
            continue;
        }
        fs::create_dir_all(path.parent().unwrap_or(to))?;
        // Counted while writing: a zip may hold more than it says.
        let written = copy_while(&mut entry, &mut open(&path)?, left, go_on)?;
        #[cfg(windows)]
        marker.apply(&path)?;
        left = left
            .checked_sub(written)
            .ok_or_else(|| bad("the zip is too large"))?;
    }
    Ok(())
}

/// Whether two entries of a zip have the same name. Of those `archive` has only the last, so the list at the end of the
/// file is counted.
pub fn has_name_twice(zip: &Path, archive: &zip::ZipArchive<File>) -> io::Result<bool> {
    let mut file = BufReader::new(File::open(zip)?);
    file.seek(SeekFrom::Start(archive.central_directory_start()))?;
    let mut count = 0;
    loop {
        // The mark of an entry, 24 bytes, the lengths of its name, extra field and comment, 12 bytes, and these three.
        let mut entry = [0; 46];
        match file.read_exact(&mut entry) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            read => read?,
        }
        if !entry.starts_with(b"PK\x01\x02") {
            break;
        }
        let length = |at: usize| i64::from(u16::from_le_bytes([entry[at], entry[at + 1]]));
        file.seek_relative(length(28) + length(30) + length(32))?;
        count += 1;
    }
    Ok(count != archive.len())
}

/// Now, as the launcher stamps its files: `yyyyMMdd-HHmmss` in local time.
pub fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_file_replaces_the_old_one_and_leaves_nothing_else() {
        let dir = TempDir::new("whole").unwrap();
        let file = dir.path().join("a").join("x.txt");
        write_whole(&file, b"one").unwrap();
        write_whole(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
        let hash = sha256(&file).unwrap();
        assert_eq!(
            hash,
            "3FC4CCFE745870E2C0D99F71F30FF0656C8DEDD41CC1D7D3D376B0DBE685E2F3"
        );
    }

    #[test]
    fn a_folder_that_an_earlier_program_left_is_not_used_again() {
        let dir = TempDir::new("left").unwrap();
        let first = TempDir::inside(dir.path(), "x").unwrap();
        let name = first.path().file_name().unwrap().to_str().unwrap();
        let (start, number) = name.rsplit_once('-').unwrap();
        let number: u32 = number.parse().unwrap();
        for n in number + 1..number + 200 {
            fs::create_dir(dir.path().join(format!("{start}-{n}"))).unwrap();
        }
        TempDir::inside(dir.path(), "x").unwrap();
    }

    fn zip_with(dir: &Path, names: &[&str]) -> PathBuf {
        let path = dir.join("x.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for name in names {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"12345").unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[cfg(windows)]
    #[test]
    fn download_marker_too_large_stops_extraction_before_writing_files() {
        let dir = TempDir::new("marked-archive").unwrap();
        let to = dir.path().join("out");
        let archive = zip_with(dir.path(), &["example.dll"]);
        fs::write(DownloadMarker::stream(&archive), vec![0; 65537]).unwrap();
        assert_eq!(
            unzip(&archive, &to, 100).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!to.exists());
    }

    #[test]
    fn a_zip_stays_inside_its_folder_and_its_size() {
        let dir = TempDir::new("zip").unwrap();
        let to = dir.path().join("out");
        for name in [
            "../x",
            "a/../../x",
            "/x",
            "C:/x",
            "a/CON.txt",
            "com1",
            "a /x",
            "x:y",
        ] {
            assert!(
                unzip(&zip_with(dir.path(), &["ok", name]), &to, 100).is_err(),
                "{name}"
            );
            assert!(!to.exists(), "{name}");
        }
        let good = zip_with(dir.path(), &["a.txt", "b/c.txt"]);
        assert!(unzip(&good, &to, 9).is_err());
        unzip(&good, &to, 10).unwrap();
        assert_eq!(fs::read(to.join("b").join("c.txt")).unwrap(), b"12345");
    }

    #[test]
    fn a_zip_with_one_name_twice_is_not_unpacked() {
        let dir = TempDir::new("twice").unwrap();
        let to = dir.path().join("out");
        let zip = zip_with(dir.path(), &["one", "b/c.txt", "two"]);
        crate::saves::tests::same_names(&zip, "one", "two");
        assert!(unzip(&zip, &to, 100).is_err());
        assert!(!to.exists());
    }

    #[test]
    fn a_zip_does_not_write_through_a_link() {
        let dir = TempDir::new("zip-link").unwrap();
        let (to, other) = (dir.path().join("out"), dir.path().join("other"));
        write_whole(&other.join("kept"), b"kept").unwrap();
        fs::create_dir(&to).unwrap();
        crate::testing::link(&other, &to.join("link"));
        crate::testing::link(&other.join("kept"), &to.join("file"));
        for name in ["link/x", "file"] {
            assert!(unzip(&zip_with(dir.path(), &[name]), &to, 100).is_err());
        }
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        assert_eq!(fs::read(other.join("kept")).unwrap(), b"kept");
    }

    #[test]
    fn a_new_file_does_not_replace_one() {
        let dir = TempDir::new("move-new").unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        move_new(&a, &b).unwrap();
        assert!(!a.exists());
        let e = write_new(&b, b"other").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"a");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_tree_is_copied_over_what_is_there() {
        let dir = TempDir::new("tree").unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        write_whole(&a.join("s").join("x"), b"new").unwrap();
        write_whole(&b.join("s").join("x"), b"old").unwrap();
        write_whole(&b.join("y"), b"kept").unwrap();
        copy_tree(&a, &b).unwrap();
        assert_eq!(fs::read(b.join("s").join("x")).unwrap(), b"new");
        assert!(b.join("y").exists());
    }
}
