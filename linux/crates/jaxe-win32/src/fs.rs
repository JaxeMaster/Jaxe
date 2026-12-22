#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals)]
#![allow(clippy::too_many_arguments)]

use crate::fail;
pub use crate::winerror::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_DIR_NOT_EMPTY, ERROR_DIRECTORY,
    ERROR_DISK_FULL, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_FILENAME_EXCED_RANGE,
    ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_HANDLE, ERROR_INVALID_NAME,
    ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_MORE_FILES,
    ERROR_NOT_ENOUGH_MEMORY, ERROR_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_READ_FAULT,
    ERROR_SHARING_VIOLATION, ERROR_SUCCESS, ERROR_TOO_MANY_OPEN_FILES, ERROR_WAIT_TIMEOUT,
};
use crate::file_hooks;
use jaxe_probe::{Condvar, Mutex, MutexGuard};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_void};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

pub type HANDLE = *mut c_void;
pub type BOOL = i32;

pub const INVALID_HANDLE_VALUE: HANDLE = usize::MAX as HANDLE;
pub const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
pub const INVALID_SET_FILE_POINTER: u32 = u32::MAX;
pub const INVALID_FILE_SIZE: u32 = u32::MAX;
pub const INFINITE: u32 = u32::MAX;
pub const MAX_PATH: usize = 260;

const STATUS_SUCCESS: usize = 0;
const STATUS_END_OF_FILE: usize = 0xC000_0011;

pub const GENERIC_READ: u32 = 0x8000_0000;
pub const GENERIC_WRITE: u32 = 0x4000_0000;
pub const GENERIC_EXECUTE: u32 = 0x2000_0000;
pub const GENERIC_ALL: u32 = 0x1000_0000;
pub const FILE_READ_DATA: u32 = 0x0001;
pub const FILE_WRITE_DATA: u32 = 0x0002;
pub const FILE_APPEND_DATA: u32 = 0x0004;
pub const FILE_READ_ATTRIBUTES: u32 = 0x0080;
pub const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
pub const DELETE: u32 = 0x0001_0000;

pub const CREATE_NEW: u32 = 1;
pub const CREATE_ALWAYS: u32 = 2;
pub const OPEN_EXISTING: u32 = 3;
pub const OPEN_ALWAYS: u32 = 4;
pub const TRUNCATE_EXISTING: u32 = 5;

pub const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
pub const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
pub const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x0000_0020;
pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
pub const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

pub const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
pub const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
pub const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
pub const FILE_FLAG_RANDOM_ACCESS: u32 = 0x1000_0000;
pub const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
pub const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
pub const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

pub const FILE_TYPE_UNKNOWN: u32 = 0;
pub const FILE_TYPE_DISK: u32 = 1;
pub const FILE_TYPE_CHAR: u32 = 2;
pub const FILE_TYPE_PIPE: u32 = 3;

pub const FILE_BEGIN: u32 = 0;
pub const FILE_CURRENT: u32 = 1;
pub const FILE_END: u32 = 2;

pub const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
pub const MOVEFILE_COPY_ALLOWED: u32 = 0x0000_0002;

pub const COPY_FILE_FAIL_IF_EXISTS: u32 = 0x0000_0001;
pub const SYMBOLIC_LINK_FLAG_DIRECTORY: u32 = 0x1;
pub const SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE: u32 = 0x2;

pub const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
pub const PIPE_READMODE_MESSAGE: u32 = 0x0000_0002;
pub const PIPE_WAIT: u32 = 0x0000_0000;
pub const PIPE_NOWAIT: u32 = 0x0000_0001;

pub const GetFileExInfoStandard: i32 = 0;

pub const FileBasicInfo: i32 = 0;
pub const FileStandardInfo: i32 = 1;
pub const FileNameInfo: i32 = 2;
pub const FileDispositionInfo: i32 = 4;
pub const FileEndOfFileInfo: i32 = 6;

pub const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
pub const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
pub const STD_ERROR_HANDLE: u32 = (-12i32) as u32;

// Windows FILETIME ticks (100 ns) between 1601-01-01 and 1970-01-01.
const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FILETIME {
    pub dwLowDateTime: u32,
    pub dwHighDateTime: u32,
}

impl FILETIME {
    fn from_ticks(ticks: u64) -> Self {
        Self {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        }
    }

    fn ticks(self) -> u64 {
        (u64::from(self.dwHighDateTime) << 32) | u64::from(self.dwLowDateTime)
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WIN32_FILE_ATTRIBUTE_DATA {
    pub dwFileAttributes: u32,
    pub ftCreationTime: FILETIME,
    pub ftLastAccessTime: FILETIME,
    pub ftLastWriteTime: FILETIME,
    pub nFileSizeHigh: u32,
    pub nFileSizeLow: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BY_HANDLE_FILE_INFORMATION {
    pub dwFileAttributes: u32,
    pub ftCreationTime: FILETIME,
    pub ftLastAccessTime: FILETIME,
    pub ftLastWriteTime: FILETIME,
    pub dwVolumeSerialNumber: u32,
    pub nFileSizeHigh: u32,
    pub nFileSizeLow: u32,
    pub nNumberOfLinks: u32,
    pub nFileIndexHigh: u32,
    pub nFileIndexLow: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WIN32_FIND_DATA<T> {
    pub dwFileAttributes: u32,
    pub ftCreationTime: FILETIME,
    pub ftLastAccessTime: FILETIME,
    pub ftLastWriteTime: FILETIME,
    pub nFileSizeHigh: u32,
    pub nFileSizeLow: u32,
    pub dwReserved0: u32,
    pub dwReserved1: u32,
    pub cFileName: [T; MAX_PATH],
    pub cAlternateFileName: [T; 14],
}

pub type WIN32_FIND_DATAW = WIN32_FIND_DATA<u16>;
pub type WIN32_FIND_DATAA = WIN32_FIND_DATA<u8>;

impl<T: Copy + Default> Default for WIN32_FIND_DATA<T> {
    fn default() -> Self {
        Self {
            dwFileAttributes: 0,
            ftCreationTime: FILETIME::default(),
            ftLastAccessTime: FILETIME::default(),
            ftLastWriteTime: FILETIME::default(),
            nFileSizeHigh: 0,
            nFileSizeLow: 0,
            dwReserved0: 0,
            dwReserved1: 0,
            cFileName: [T::default(); MAX_PATH],
            cAlternateFileName: [T::default(); 14],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct OVERLAPPED_0_0 {
    pub Offset: u32,
    pub OffsetHigh: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union OVERLAPPED_0 {
    pub Anonymous: OVERLAPPED_0_0,
    pub Pointer: *mut c_void,
}

impl Default for OVERLAPPED_0 {
    fn default() -> Self {
        Self {
            Anonymous: OVERLAPPED_0_0::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OVERLAPPED {
    pub Internal: usize,
    pub InternalHigh: usize,
    pub Anonymous: OVERLAPPED_0,
    pub hEvent: HANDLE,
}

impl Default for OVERLAPPED {
    fn default() -> Self {
        // SAFETY: plain integers and raw pointers; all-zero is valid.
        unsafe { core::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OVERLAPPED_ENTRY {
    pub lpCompletionKey: usize,
    pub lpOverlapped: *mut OVERLAPPED,
    pub Internal: usize,
    pub dwNumberOfBytesTransferred: u32,
}

impl Default for OVERLAPPED_ENTRY {
    fn default() -> Self {
        // SAFETY: plain integers and raw pointers; all-zero is valid.
        unsafe { core::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CREATEFILE2_EXTENDED_PARAMETERS {
    pub dwSize: u32,
    pub dwFileAttributes: u32,
    pub dwFileFlags: u32,
    pub dwSecurityQosFlags: u32,
    pub lpSecurityAttributes: *mut c_void,
    pub hTemplateFile: HANDLE,
}

impl Default for CREATEFILE2_EXTENDED_PARAMETERS {
    fn default() -> Self {
        // SAFETY: plain integers and raw pointers; all-zero is valid.
        unsafe { core::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FILE_BASIC_INFO {
    pub CreationTime: i64,
    pub LastAccessTime: i64,
    pub LastWriteTime: i64,
    pub ChangeTime: i64,
    pub FileAttributes: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FILE_STANDARD_INFO {
    pub AllocationSize: i64,
    pub EndOfFile: i64,
    pub NumberOfLinks: u32,
    pub DeletePending: u8,
    pub Directory: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FILE_DISPOSITION_INFO {
    pub DeleteFile: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FILE_END_OF_FILE_INFO {
    pub EndOfFile: i64,
}

pub fn last_error() -> u32 {
    crate::thread::last_error()
}

pub fn set_last_error(code: u32) {
    crate::thread::set_last_error(code);
}

pub fn errno_to_win32(errno: i32) -> u32 {
    match errno {
        0 => ERROR_SUCCESS,
        libc::ENOENT => ERROR_FILE_NOT_FOUND,
        libc::ENOTDIR => ERROR_PATH_NOT_FOUND,
        libc::EACCES | libc::EPERM | libc::EROFS | libc::EISDIR => ERROR_ACCESS_DENIED,
        libc::EEXIST => ERROR_ALREADY_EXISTS,
        libc::EBADF => ERROR_INVALID_HANDLE,
        libc::ENOMEM => ERROR_NOT_ENOUGH_MEMORY,
        libc::EMFILE | libc::ENFILE => ERROR_TOO_MANY_OPEN_FILES,
        libc::EINVAL => ERROR_INVALID_PARAMETER,
        libc::ENOSPC | libc::EDQUOT => ERROR_DISK_FULL,
        libc::ENOTEMPTY => ERROR_DIR_NOT_EMPTY,
        libc::ENAMETOOLONG => ERROR_FILENAME_EXCED_RANGE,
        libc::ETIMEDOUT => ERROR_WAIT_TIMEOUT,
        _ => ERROR_INVALID_PARAMETER,
    }
}

fn win32<T>(result: io::Result<T>) -> Result<T, u32> {
    result.map_err(|error| io_error_to_win32(&error))
}

fn last_os_error() -> u32 {
    io_error_to_win32(&io::Error::last_os_error())
}

fn report<T>(result: Result<T, u32>, failed: T) -> T {
    set_last_error(result.as_ref().err().copied().unwrap_or(ERROR_SUCCESS));
    result.unwrap_or(failed)
}

fn succeeded(result: Result<(), u32>) -> BOOL {
    report(result.map(|()| 1), 0)
}

unsafe fn put<T: Copy>(out: *mut T, value: T) {
    if !out.is_null() {
        unsafe { *out = value };
    }
}

pub fn io_error_to_win32(error: &io::Error) -> u32 {
    if let Some(code) = error.raw_os_error() {
        return errno_to_win32(code);
    }
    match error.kind() {
        io::ErrorKind::NotFound => ERROR_FILE_NOT_FOUND,
        io::ErrorKind::PermissionDenied => ERROR_ACCESS_DENIED,
        io::ErrorKind::AlreadyExists => ERROR_ALREADY_EXISTS,
        io::ErrorKind::InvalidInput => ERROR_INVALID_PARAMETER,
        io::ErrorKind::TimedOut => ERROR_WAIT_TIMEOUT,
        io::ErrorKind::UnexpectedEof => ERROR_HANDLE_EOF,
        _ => ERROR_INVALID_PARAMETER,
    }
}

/// `Z:` defaults to `/` (matching Wine) unless remounted with [`mount_at`].
static DRIVES: LazyLock<Mutex<HashMap<char, PathBuf>>> = LazyLock::new(|| {
    let mut map = HashMap::new();
    map.insert('Z', PathBuf::from("/"));
    Mutex::new(map)
});

fn drives() -> MutexGuard<'static, HashMap<char, PathBuf>> {
    DRIVES.lock().unwrap_or_else(|e| e.into_inner())
}

fn canonical_root(root: &Path) -> PathBuf {
    let base = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let abs = std::path::absolute(base).unwrap_or_else(|_| base.to_owned());
    let bytes = abs.as_os_str().as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    PathBuf::from(OsStr::from_bytes(&bytes[..end]))
}

pub fn mount(root: &Path) -> Option<char> {
    let root = canonical_root(root);
    let mut table = drives();
    if let Some((&letter, _)) = table.iter().find(|(_, r)| **r == root) {
        return Some(letter);
    }
    let letter = (b'D'..=b'Z')
        .rev()
        .map(char::from)
        .find(|l| !table.contains_key(l))?;
    table.insert(letter, root);
    Some(letter)
}

pub fn mount_at(letter: char, root: &Path) {
    let letter = letter.to_ascii_uppercase();
    if !letter.is_ascii_uppercase() {
        return;
    }
    let root = canonical_root(root);
    drives().insert(letter, root);
}

pub fn unmount(letter: char) -> Option<PathBuf> {
    drives().remove(&letter.to_ascii_uppercase())
}

pub fn drive_root(letter: char) -> Option<PathBuf> {
    drives().get(&letter.to_ascii_uppercase()).cloned()
}

pub fn logical_drives_mask() -> u32 {
    let table = drives();
    let mut mask = 0u32;
    for &letter in table.keys() {
        if let Some(bit) = (letter as u32).checked_sub('A' as u32)
            && bit < 26
        {
            mask |= 1u32 << bit;
        }
    }
    mask
}

const DIR_CACHE_CAP: usize = 4096;

struct CachedDir {
    /// Any lookup against a cached directory whose `mtime` still matches is
    /// authoritative for both positive hits and negative misses.
    mtime: (i64, i64),
    entries: HashMap<String, OsString>,
}

static DIR_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedDir>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn dir_cache() -> MutexGuard<'static, HashMap<PathBuf, CachedDir>> {
    DIR_CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn dir_mtime(dir: &Path) -> Option<(i64, i64)> {
    let meta = std::fs::metadata(dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    Some((meta.mtime(), meta.mtime_nsec()))
}

fn lookup_dir_entry(dir: &Path, component: &str) -> Option<OsString> {
    let mtime = dir_mtime(dir)?;
    let key = component.to_lowercase();

    if let Some(cached) = dir_cache().get(dir)
        && cached.mtime == mtime
    {
        return cached.entries.get(&key).cloned();
    }

    // Scan outside the global cache mutex.
    let mut map = HashMap::new();
    let rd = std::fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_lowercase();
        map.entry(lower).or_insert(name);
    }
    let found = map.get(&key).cloned();
    // Re-read mtime after scanning so a concurrent mutation during `read_dir`
    // is not cached under a stale timestamp.
    if dir_mtime(dir).unwrap_or(mtime) == mtime {
        let mut cache = dir_cache();
        if cache.len() >= DIR_CACHE_CAP && !cache.contains_key(dir) {
            cache.clear();
        }
        cache.insert(
            dir.to_owned(),
            CachedDir {
                mtime,
                entries: map,
            },
        );
    }
    found
}

pub fn invalidate_parent_cache(path: &Path) {
    if let Some(parent) = path.parent() {
        dir_cache().remove(parent);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveMode {
    Existing,
    /// Parent directories must exist (resolved case-insensitively); the final
    /// leaf resolves to an existing case-variant if present, else keeps the
    /// caller's casing.
    Create,
}

fn drive_letter(path: &str) -> Option<char> {
    match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase().into())
        }
        _ => None,
    }
}

/// `..` never escapes past `anchor_root`.
fn parse_win_path(raw: &str) -> Result<(PathBuf, Vec<String>), u32> {
    if raw.is_empty() {
        return Err(ERROR_PATH_NOT_FOUND);
    }
    let s = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"))
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(raw);

    let (anchor, tail) = if let Some(letter) = drive_letter(s) {
        (drive_root(letter).ok_or(ERROR_PATH_NOT_FOUND)?, &s[2..])
    } else if let Some(rest) = s.strip_prefix('/') {
        (PathBuf::from("/"), rest)
    } else if let Some(rest) = s.strip_prefix('\\') {
        (PathBuf::from("/"), rest)
    } else {
        let cwd = win32(std::env::current_dir())?;
        (cwd, s)
    };

    let mut parts: Vec<String> = Vec::new();
    for seg in tail.split(['\\', '/']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_owned()),
        }
    }
    Ok((anchor, parts))
}

/// The one settings shadow installed before the title starts. In a normal run path resolution
/// checks an empty slot without taking a lock or doing any extra filesystem work.
static SHADOW: std::sync::OnceLock<Shadow> = std::sync::OnceLock::new();

struct Shadow {
    original: PathBuf,
    copy: PathBuf,
}

impl Shadow {
    fn maps(&self, host: &Path) -> bool {
        host == self.original || host.canonicalize().is_ok_and(|path| path == self.original)
    }
}

/// Install an existing file as the title's private copy, including for aliases of `from`.
pub fn redirect(from: &Path, to: &Path) -> io::Result<()> {
    let shadow = Shadow { original: from.canonicalize()?, copy: to.canonicalize()? };
    if shadow.original == shadow.copy {
        return Err(io::Error::other("the shadow names the original file"));
    }
    SHADOW.set(shadow).map_err(|_shadow| io::Error::other("a settings shadow is already installed"))
}

pub fn resolve_path(win_path: &str, mode: ResolveMode) -> Result<PathBuf, u32> {
    resolve_with(win_path, mode, SHADOW.get())
}

fn resolve_with(win_path: &str, mode: ResolveMode, shadow: Option<&Shadow>) -> Result<PathBuf, u32> {
    let host = resolve_on_disk(win_path, mode)?;
    if let Some(shadow) = shadow.filter(|s| s.maps(&host)) {
        if mode == ResolveMode::Existing && !shadow.copy.exists() {
            return Err(ERROR_FILE_NOT_FOUND);
        }
        return Ok(shadow.copy.clone());
    }
    Ok(host)
}

fn resolve_on_disk(win_path: &str, mode: ResolveMode) -> Result<PathBuf, u32> {
    let (anchor, parts) = parse_win_path(win_path)?;
    if parts.is_empty() {
        return if anchor.exists() {
            Ok(anchor)
        } else {
            Err(ERROR_PATH_NOT_FOUND)
        };
    }

    let mut exact = anchor.clone();
    exact.extend(&parts);
    if exact.symlink_metadata().is_ok() {
        return Ok(exact);
    }
    let leaf = parts.len() - 1;
    match walk(anchor, &parts) {
        Ok(path) => Ok(path),
        Err((mut cur, idx)) if idx == leaf && mode == ResolveMode::Create => {
            if !cur.is_dir() {
                return Err(ERROR_PATH_NOT_FOUND);
            }
            cur.push(&parts[idx]);
            Ok(cur)
        }
        // Missing intermediate component -> PATH_NOT_FOUND; missing leaf -> FILE_NOT_FOUND.
        Err((_, idx)) if idx < leaf => Err(ERROR_PATH_NOT_FOUND),
        Err(_) => Err(ERROR_FILE_NOT_FOUND),
    }
}

fn walk(mut cur: PathBuf, parts: &[String]) -> Result<PathBuf, (PathBuf, usize)> {
    for (idx, part) in parts.iter().enumerate() {
        let direct = cur.join(part);
        if direct.symlink_metadata().is_ok() {
            cur = direct;
        } else if let Some(actual) = lookup_dir_entry(&cur, part) {
            cur.push(actual);
        } else {
            return Err((cur, idx));
        }
    }
    Ok(cur)
}

fn lexical_path(raw: &str) -> Result<PathBuf, u32> {
    let (mut path, parts) = parse_win_path(raw)?;
    path.extend(parts);
    Ok(path)
}

pub(crate) trait Text: Copy + Default + PartialEq + 'static {
    fn encode(text: &str) -> Vec<Self>;
    fn from_wide(unit: u16) -> Self;
    fn to_wide(self) -> u16;
}

impl Text for u16 {
    fn encode(text: &str) -> Vec<Self> {
        text.encode_utf16().collect()
    }

    fn from_wide(unit: u16) -> Self {
        unit
    }

    fn to_wide(self) -> u16 {
        self
    }
}

impl Text for u8 {
    fn encode(text: &str) -> Vec<Self> {
        text.as_bytes().to_vec()
    }

    fn from_wide(unit: u16) -> Self {
        unit as u8
    }

    fn to_wide(self) -> u16 {
        u16::from(self)
    }
}

impl Text for i8 {
    fn encode(text: &str) -> Vec<Self> {
        text.bytes().map(|b| b as i8).collect()
    }

    fn from_wide(unit: u16) -> Self {
        unit as i8
    }

    fn to_wide(self) -> u16 {
        u16::from(self as u8)
    }
}

pub(crate) unsafe fn text_len<T: Text>(ptr: *const T) -> usize {
    (0..)
        .take_while(|&i| unsafe { ptr.add(i).read_unaligned() } != T::default())
        .count()
}

pub(crate) unsafe fn wide_limited(ptr: *const u16, limit: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let units = (0..limit).map(|i| unsafe { ptr.add(i).read_unaligned() }).take_while(|&u| u != 0);
    Some(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect())
}

pub(crate) unsafe fn read_lossy<T: Text>(ptr: *const T) -> Option<String> {
    unsafe { read_with(ptr, |bytes| String::from_utf8_lossy(bytes).into_owned()) }
}

pub(crate) unsafe fn read_text<T: Text>(ptr: *const T) -> Option<String> {
    unsafe { read_with(ptr, narrow_text) }
}

unsafe fn read_with<T: Text>(ptr: *const T, narrow: fn(&[u8]) -> String) -> Option<String> {
    if size_of::<T>() == 2 {
        return unsafe { wide_to_string(ptr.cast()) };
    }
    (!ptr.is_null()).then(|| narrow(unsafe { CStr::from_ptr(ptr.cast()) }.to_bytes()))
}

/// # Safety
/// `ptr` must be null or point to a valid NUL-terminated UTF-16 string.
pub unsafe fn wide_to_string(ptr: *const u16) -> Option<String> {
    unsafe { wide_limited(ptr, usize::MAX) }
}

/// # Safety
/// `ptr` must be null or point to a valid NUL-terminated C string.
pub unsafe fn narrow_to_string(ptr: *const c_char) -> Option<String> {
    unsafe { read_text(ptr) }
}

pub(crate) fn write_text<T: Text>(text: &str, buf: *mut T, cap: u32) -> u32 {
    let units = T::encode(text);
    if buf.is_null() || (cap as usize) <= units.len() {
        return units.len() as u32 + 1;
    }
    unsafe { copy_text(&units, buf, cap as usize) as u32 }
}

pub(crate) unsafe fn copy_text<T: Text>(units: &[T], buf: *mut T, cap: usize) -> usize {
    if cap == 0 { return 0; }
    let count = (cap - 1).min(units.len());
    unsafe {
        std::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), buf.cast(), count * size_of::<T>());
        buf.add(count).write_unaligned(T::default());
    }
    count
}

/// UTF-8, or else one character for each byte.
fn narrow_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

pub fn host_to_win_path(path: &Path) -> String {
    let table = drives();
    let mut best: Option<(char, usize, &Path)> = None;
    for (&letter, root) in table.iter() {
        if let Ok(rel) = path.strip_prefix(root) {
            let root_len = root.as_os_str().as_bytes().len();
            if best.is_none_or(|(_, len, _)| root_len > len) {
                best = Some((letter, root_len, rel));
            }
        }
    }
    if let Some((letter, _, rel)) = best {
        let tail = rel.to_string_lossy().replace('/', "\\");
        if tail.is_empty() {
            format!("{letter}:\\")
        } else {
            format!("{letter}:\\{tail}")
        }
    } else {
        let s = path.to_string_lossy().replace('/', "\\");
        format!("Z:{s}")
    }
}

struct StdHandle(RawFd);

static STD_HANDLES: [LazyLock<usize>; 3] = [
    LazyLock::new(|| std_handle(libc::STDIN_FILENO)),
    LazyLock::new(|| std_handle(libc::STDOUT_FILENO)),
    LazyLock::new(|| std_handle(libc::STDERR_FILENO)),
];
static STD_OVERRIDES: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

fn std_handle(fd: RawFd) -> usize {
    crate::sync::register_external_handle(Arc::new(StdHandle(fd))).unwrap_or(INVALID_HANDLE_VALUE)
        as usize
}

fn std_slot(which: u32) -> Option<usize> {
    [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .iter()
        .position(|&handle| handle == which)
}

struct CompletionPacket {
    key: usize,
    overlapped: *mut OVERLAPPED,
    bytes: u32,
}

// SAFETY: `overlapped` is a caller-owned pointer passed through IOCP, matching
// Win32's cross-thread IOCP completion semantics.
unsafe impl Send for CompletionPacket {}

struct Iocp {
    queue: Mutex<VecDeque<CompletionPacket>>,
    ready: Condvar,
}

impl Iocp {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
        })
    }

    fn post(&self, packet: CompletionPacket) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.push_back(packet);
        self.ready.notify_one();
    }

    fn pop(&self, timeout_ms: u32) -> Option<CompletionPacket> {
        let deadline = (timeout_ms != INFINITE)
            .then(|| Instant::now() + Duration::from_millis(u64::from(timeout_ms)));
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(pkt) = q.pop_front() {
                return Some(pkt);
            }
            q = match deadline {
                None => self.ready.wait(q).unwrap_or_else(|e| e.into_inner()),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.ready
                        .wait_timeout(q, left)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        }
    }

    fn pop_many(&self, max: usize, timeout_ms: u32) -> Vec<CompletionPacket> {
        let mut out = Vec::new();
        if max == 0 {
            return out;
        }
        let Some(first) = self.pop(timeout_ms) else {
            return out;
        };
        out.push(first);
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        while out.len() < max {
            let Some(pkt) = q.pop_front() else {
                break;
            };
            out.push(pkt);
        }
        out
    }
}

struct OpenFile {
    file: File,
    path: PathBuf,
    is_dir: bool,
    delete_on_close: AtomicBool,
    iocp: Mutex<Option<(Arc<Iocp>, usize)>>,
    /// The watchers that claimed this file when the title opened it to read.
    claims: Option<Arc<file_hooks::Claims>>,
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        if self.delete_on_close.load(Ordering::Acquire) {
            if self.is_dir {
                let _ = std::fs::remove_dir(&self.path);
            } else {
                let _ = std::fs::remove_file(&self.path);
            }
            invalidate_parent_cache(&self.path);
        }
    }
}

impl OpenFile {
    fn post(&self, overlapped: *mut OVERLAPPED, bytes: u32) {
        let port = self.iocp.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((port, key)) = port {
            port.post(CompletionPacket {
                key,
                overlapped,
                bytes,
            });
        }
    }
}

struct FindEntry {
    name: OsString,
    meta: Metadata,
}

struct FindHandle {
    entries: Vec<FindEntry>,
    index: usize,
}

impl FindHandle {
    fn next<T: Text>(&mut self, out: &mut WIN32_FIND_DATA<T>) -> Result<(), u32> {
        let entry = self.entries.get(self.index).ok_or(ERROR_NO_MORE_FILES)?;
        fill_find_data(entry, out);
        self.index += 1;
        Ok(())
    }
}

fn register_handle<T: Send + Sync + 'static>(object: Arc<T>, failed: HANDLE) -> HANDLE {
    crate::sync::register_external_handle(object).unwrap_or_else(|| {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        failed
    })
}

fn get_file(handle: HANDLE) -> Option<Arc<OpenFile>> {
    crate::sync::lookup_external_handle::<OpenFile>(handle)
}

fn open_handle(handle: HANDLE) -> Result<Arc<OpenFile>, u32> {
    get_file(handle).ok_or(ERROR_INVALID_HANDLE)
}

/// Host path behind a file handle, for the winmem file-mapping slice.
pub(crate) fn handle_path(handle: HANDLE) -> Option<PathBuf> {
    get_file(handle).map(|file| file.path.clone())
}

fn get_iocp(handle: HANDLE) -> Option<Arc<Iocp>> {
    crate::sync::lookup_external_handle::<Iocp>(handle)
}

/// Moves a file's own position to the end of a transfer of `count` bytes at `offset`, or to the
/// file's end for one that appended (a negative offset).
pub(crate) fn move_position(file: HANDLE, offset: i64, count: u32) {
    if let Some(open) = get_file(file) {
        let to = match u64::try_from(offset) {
            Ok(offset) => SeekFrom::Start(offset + u64::from(count)),
            Err(_) => SeekFrom::End(0),
        };
        let _ = (&open.file).seek(to);
    }
}

/// Posts a finished transfer to the file's completion port, if it has one.
pub(crate) fn post_completion(file: HANDLE, overlapped: *mut OVERLAPPED, bytes: u32) {
    if let Some(open) = get_file(file) {
        open.post(overlapped, bytes);
    }
}

fn get_find(handle: HANDLE) -> Option<Arc<Mutex<FindHandle>>> {
    crate::sync::lookup_external_handle::<Mutex<FindHandle>>(handle)
}

fn std_fd(handle: HANDLE) -> Option<RawFd> {
    crate::sync::lookup_external_handle::<StdHandle>(handle).map(|s| s.0)
}

/// Closes a file handle and returns a clone of its file, with the watchers' claims on it: they
/// outlive the handle, so each claim's `close` comes when the last of the handle and the returned
/// claims is gone. None, with the handle left open, if it is not an open file or its file cannot
/// be cloned.
pub fn take_std_file_claimed(handle: HANDLE) -> Option<(File, Option<Arc<file_hooks::Claims>>)> {
    let arc = get_file(handle)?;
    let cloned = arc.file.try_clone().ok()?;
    let claims = arc.claims.clone();
    drop(arc);
    crate::sync::CloseHandle(handle);
    Some((cloned, claims))
}

pub fn open_std_file_read(win_path: &str) -> Result<File, u32> {
    let host = resolve_path(win_path, ResolveMode::Existing)?;
    win32(File::open(&host))
}

fn unix_timespec_to_filetime(secs: i64, nsecs: i64) -> FILETIME {
    let ticks = secs
        .saturating_mul(10_000_000)
        .saturating_add(nsecs / 100)
        .saturating_add(FILETIME_UNIX_EPOCH as i64);
    FILETIME::from_ticks(ticks.max(0) as u64)
}

fn filetime_to_timespec(ft: FILETIME) -> libc::timespec {
    let ticks = ft.ticks();
    if ticks <= FILETIME_UNIX_EPOCH {
        return libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
    }
    let delta = ticks - FILETIME_UNIX_EPOCH;
    libc::timespec {
        tv_sec: (delta / 10_000_000) as libc::time_t,
        tv_nsec: ((delta % 10_000_000) * 100) as libc::c_long,
    }
}

fn metadata_attributes(meta: &Metadata, name: Option<&OsStr>) -> u32 {
    let mut attrs = 0u32;
    if meta.is_dir() {
        attrs |= FILE_ATTRIBUTE_DIRECTORY;
    }
    if meta.file_type().is_symlink() {
        attrs |= FILE_ATTRIBUTE_REPARSE_POINT;
    }
    if meta.permissions().readonly() && !meta.is_dir() {
        attrs |= FILE_ATTRIBUTE_READONLY;
    }
    if let Some(n) = name
        && n.as_bytes().starts_with(b".")
        && n != "."
        && n != ".."
    {
        attrs |= FILE_ATTRIBUTE_HIDDEN;
    }
    if attrs == 0 {
        attrs = FILE_ATTRIBUTE_NORMAL;
    }
    attrs
}

fn metadata_times(meta: &Metadata) -> (FILETIME, FILETIME, FILETIME) {
    let ctime = unix_timespec_to_filetime(meta.ctime(), meta.ctime_nsec());
    let atime = unix_timespec_to_filetime(meta.atime(), meta.atime_nsec());
    let mtime = unix_timespec_to_filetime(meta.mtime(), meta.mtime_nsec());
    (ctime, atime, mtime)
}

fn attribute_data(meta: &Metadata, name: Option<&OsStr>) -> WIN32_FILE_ATTRIBUTE_DATA {
    let (c, a, m) = metadata_times(meta);
    let size = if meta.is_dir() { 0 } else { meta.len() };
    WIN32_FILE_ATTRIBUTE_DATA {
        dwFileAttributes: metadata_attributes(meta, name),
        ftCreationTime: c,
        ftLastAccessTime: a,
        ftLastWriteTime: m,
        nFileSizeHigh: (size >> 32) as u32,
        nFileSizeLow: size as u32,
    }
}

fn fill_find_data<T: Text>(entry: &FindEntry, out: &mut WIN32_FIND_DATA<T>) {
    let data = attribute_data(&entry.meta, Some(&entry.name));
    *out = WIN32_FIND_DATA {
        dwFileAttributes: data.dwFileAttributes,
        ftCreationTime: data.ftCreationTime,
        ftLastAccessTime: data.ftLastAccessTime,
        ftLastWriteTime: data.ftLastWriteTime,
        nFileSizeHigh: data.nFileSizeHigh,
        nFileSizeLow: data.nFileSizeLow,
        ..WIN32_FIND_DATA::default()
    };
    let units = if size_of::<T>() == 1 {
        entry.name.as_bytes().iter().map(|&b| T::from_wide(b.into())).collect()
    } else {
        T::encode(&entry.name.to_string_lossy())
    };
    let count = units.len().min(MAX_PATH - 1);
    out.cFileName[..count].copy_from_slice(&units[..count]);
}

pub fn wildcard_matches(pattern: &str, name: &str) -> bool {
    if pattern == "*" || pattern == "*.*" {
        return true;
    }
    let pat: Vec<char> = pattern.to_lowercase().chars().collect();
    let txt: Vec<char> = name.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    // Windows quirk: trailing `.*` matches a filename without an extension.
    while pi < pat.len() {
        if pat[pi] == '*' {
            pi += 1;
        } else if pat[pi] == '.' && pi + 1 < pat.len() && pat[pi + 1] == '*' && !txt.contains(&'.')
        {
            pi += 2;
        } else {
            break;
        }
    }
    pi == pat.len()
}

/// Note: Linux `open(2)` does not enforce Win32 `dwShareMode` sharing
/// conflicts, so `_dwShareMode` is intentionally ignored and
/// `ERROR_SHARING_VIOLATION` is not returned.
fn create_file_inner(path: &str, access: u32, disposition: u32, flags: u32) -> HANDLE {
    match open_file(path, access, disposition, flags) {
        Ok((open, code)) => {
            set_last_error(code);
            register_handle(Arc::new(open), INVALID_HANDLE_VALUE)
        }
        Err(code) => {
            set_last_error(code);
            INVALID_HANDLE_VALUE
        }
    }
}

fn open_file(
    path: &str,
    access: u32,
    disposition: u32,
    flags: u32,
) -> Result<(OpenFile, u32), u32> {
    let want_read = access & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA) != 0;
    let want_write = access
        & (GENERIC_WRITE
            | GENERIC_ALL
            | FILE_WRITE_DATA
            | FILE_APPEND_DATA
            | FILE_WRITE_ATTRIBUTES
            | DELETE)
        != 0;
    let want_append = access & FILE_APPEND_DATA != 0
        && access & (GENERIC_WRITE | GENERIC_ALL | FILE_WRITE_DATA) == 0;

    let mode = match disposition {
        CREATE_NEW | CREATE_ALWAYS | OPEN_ALWAYS => ResolveMode::Create,
        OPEN_EXISTING | TRUNCATE_EXISTING => ResolveMode::Existing,
        _ => return Err(ERROR_INVALID_PARAMETER),
    };
    let host = resolve_path(path, mode)?;
    let existed = host.symlink_metadata().is_ok();
    let is_dir = existed && host.is_dir();

    let mut opts = OpenOptions::new();
    if is_dir {
        if flags & FILE_FLAG_BACKUP_SEMANTICS == 0
            || !matches!(disposition, OPEN_EXISTING | OPEN_ALWAYS)
        {
            return Err(ERROR_ACCESS_DENIED);
        }
        opts.read(true).custom_flags(libc::O_DIRECTORY);
    } else {
        // Attribute-only opens (access == 0) open read-only on Linux so fstat works.
        if want_write {
            opts.write(true).read(want_read).append(want_append);
        } else {
            opts.read(true);
        }
        match disposition {
            CREATE_NEW => {
                opts.create_new(true).write(true);
            }
            CREATE_ALWAYS => {
                opts.create(true).truncate(true).write(true);
            }
            OPEN_ALWAYS if want_write || !existed => {
                opts.create(true).write(true);
            }
            TRUNCATE_EXISTING if !want_write => return Err(ERROR_INVALID_PARAMETER),
            TRUNCATE_EXISTING => {
                opts.truncate(true);
            }
            _ => {}
        }
        if flags & FILE_FLAG_WRITE_THROUGH != 0 {
            opts.custom_flags(libc::O_SYNC);
        }
    }

    let file = opts.open(&host).map_err(|e| {
        if disposition == CREATE_NEW && e.kind() == io::ErrorKind::AlreadyExists {
            ERROR_FILE_EXISTS
        } else {
            io_error_to_win32(&e)
        }
    })?;
    // Asked before the last error is set: a watcher may call into the host.
    let read_only = !is_dir && want_read && !want_write && matches!(mode, ResolveMode::Existing);
    let claims = if read_only && file_hooks::watching() {
        file.metadata()
            .ok()
            .filter(Metadata::is_file)
            .and_then(|meta| file_hooks::claim(path, meta.len()))
    } else {
        None
    };
    if !existed {
        invalidate_parent_cache(&host);
    }
    let code = if existed && matches!(disposition, CREATE_ALWAYS | OPEN_ALWAYS) {
        ERROR_ALREADY_EXISTS
    } else {
        ERROR_SUCCESS
    };
    let open = OpenFile {
        file,
        path: host,
        is_dir,
        delete_on_close: AtomicBool::new(flags & FILE_FLAG_DELETE_ON_CLOSE != 0),
        iocp: Mutex::new(None),
        claims,
    };
    Ok((open, code))
}

macro_rules! path_pair {
    ($wide:ident, $ansi:ident $args:tt -> $result:ty $(, $failure:expr)? => $call:expr) => {
        path_pair!(@entry $wide, u16, $args -> $result $(, $failure)? => $call);
        path_pair!(@entry $ansi, c_char, $args -> $result $(, $failure)? => $call);
    };
    (@entry $name:ident, $unit:ty,
        ($($path:ident),+ $(; $($arg:ident: $type:ty),+ $(,)?)?)
        -> $result:ty $(, $failure:expr)? => $call:expr
    ) => {
        pub unsafe extern "win64" fn $name($($path: *const $unit,)+ $($($arg: $type),+)?) -> $result {
            let paths = ($(unsafe { read_text($path) },)+);
            path_pair!(@apply paths, ($($path),+) $(, $failure)? => $call)
        }
    };
    (@apply $paths:ident, ($($path:ident),+), $failure:expr => $call:expr) => {{
        let ($(Some($path),)+) = $paths else {
            return fail(ERROR_INVALID_PARAMETER, $failure);
        };
        $call
    }};
    (@apply $paths:ident, ($($path:ident),+) => $call:expr) => {{
        let ($($path,)+) = $paths;
        $call
    }};
}

macro_rules! text_pair {
    ($($name:ident: $unit:ty),+ => $call:ident $args:tt -> $result:ty) => {
        $(text_pair!(@entry $name, $unit, $call $args -> $result);)+
    };
    (@entry $name:ident, $unit:ty, $call:ident ($($arg:ident: $type:ty),+) -> $result:ty) => {
        mod $name {
            use super::*;
            type T = $unit;
            pub unsafe extern "win64" fn $name($($arg: $type),+) -> $result {
                unsafe { $call($($arg),+) }
            }
        }
        pub use $name::$name;
    };
}

path_pair!(CreateFileW, CreateFileA(path; access: u32, _share: u32, _security: *const c_void,
    disposition: u32, flags: u32, _template: HANDLE) -> HANDLE, INVALID_HANDLE_VALUE =>
    create_file_inner(&path, access, disposition, flags));

/// # Safety
/// `lpFileName` must be null or point to a NUL-terminated UTF-16 string;
/// `pCreateExParams` must be null or point to a readable
/// [`CREATEFILE2_EXTENDED_PARAMETERS`].
pub unsafe extern "win64" fn CreateFile2(
    lpFileName: *const u16,
    dwDesiredAccess: u32,
    _dwShareMode: u32,
    dwCreationDisposition: u32,
    pCreateExParams: *const CREATEFILE2_EXTENDED_PARAMETERS,
) -> HANDLE {
    // SAFETY: caller's promise.
    let Some(path) = (unsafe { wide_to_string(lpFileName) }) else {
        return fail(ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE);
    };
    let flags = if pCreateExParams.is_null() {
        0
    } else {
        // SAFETY: caller's promise.
        let p = unsafe { &*pCreateExParams };
        p.dwFileFlags | p.dwFileAttributes
    };
    create_file_inner(&path, dwDesiredAccess, dwCreationDisposition, flags)
}

fn overlapped_event(h_event: HANDLE) -> Option<HANDLE> {
    let raw = ((h_event as usize) & !1) as HANDLE;
    (!raw.is_null()).then_some(raw)
}

unsafe fn start_transfer(done: *mut u32, buffer: *const c_void, len: u32) -> bool {
    unsafe { put(done, 0) };
    let valid = !buffer.is_null() || len == 0;
    if !valid {
        set_last_error(ERROR_INVALID_PARAMETER);
    }
    valid
}

unsafe fn overlapped_offset(overlapped: *mut OVERLAPPED) -> Option<u64> {
    let ov = unsafe { overlapped.as_ref() }?;
    if let Some(event) = overlapped_event(ov.hEvent) {
        let _ = crate::sync::ResetEvent(event);
    }
    // SAFETY: reading Offset/OffsetHigh fields of the union.
    let at = unsafe { ov.Anonymous.Anonymous };
    Some((u64::from(at.OffsetHigh) << 32) | u64::from(at.Offset))
}

fn fd_count(count: isize) -> Result<usize, u32> {
    usize::try_from(count).ok().ok_or_else(last_os_error)
}

enum Target<'a> {
    Std(RawFd),
    File(&'a OpenFile, Option<u64>),
}

unsafe fn transfer(
    handle: HANDLE,
    overlapped: *mut OVERLAPPED,
    done: *mut u32,
    ends: bool,
    op: impl FnOnce(Target<'_>) -> Result<usize, u32>,
) -> BOOL {
    let fd = std_fd(handle);
    let open = fd.is_none().then(|| get_file(handle)).flatten();
    let result = match (fd, open.as_deref()) {
        (Some(fd), _) => op(Target::Std(fd)),
        (None, Some(open)) => op(Target::File(open, unsafe { overlapped_offset(overlapped) })),
        (None, None) => Err(ERROR_INVALID_HANDLE),
    };
    let count = match result {
        Ok(count) => count,
        Err(code) => {
            return fail(code, 0);
        }
    };
    unsafe { put(done, count as u32) };
    if let Some(open) = open
        && let Some(ov) = unsafe { overlapped.as_mut() }
    {
        let eof = ends && count == 0;
        ov.Internal = if eof {
            STATUS_END_OF_FILE
        } else {
            STATUS_SUCCESS
        };
        ov.InternalHigh = count;
        let h_event = ov.hEvent;
        if let Some(event) = overlapped_event(h_event) {
            let _ = crate::sync::SetEvent(event);
        }
        if eof {
            return fail(ERROR_HANDLE_EOF, 0);
        }
        if (h_event as usize) & 1 == 0 {
            open.post(overlapped, count as u32);
        }
    }
    set_last_error(ERROR_SUCCESS);
    1
}

/// # Safety
/// `lpBuffer` must be writable for `nNumberOfBytesToRead` bytes; non-null
/// `lpNumberOfBytesRead` and `lpOverlapped` must be valid writable pointers.
pub unsafe extern "win64" fn ReadFile(
    hFile: HANDLE,
    lpBuffer: *mut c_void,
    nNumberOfBytesToRead: u32,
    lpNumberOfBytesRead: *mut u32,
    lpOverlapped: *mut OVERLAPPED,
) -> BOOL {
    if !unsafe { start_transfer(lpNumberOfBytesRead, lpBuffer, nNumberOfBytesToRead) } {
        return 0;
    }
    let len = nNumberOfBytesToRead as usize;
    // SAFETY: caller promises `lpBuffer` is writable for `len` bytes.
    let buf = if len == 0 {
        &mut [][..]
    } else {
        unsafe { std::slice::from_raw_parts_mut(lpBuffer.cast::<u8>(), len) }
    };
    // The kernel writes into the title's buffer: write-watched card pages are opened for it.
    let _opened = jaxe_linux::mem::dirty::open(lpBuffer as usize, len);
    let read = |target: Target<'_>| match target {
        // SAFETY: valid POSIX stdio fd and writable buffer.
        Target::Std(fd) => fd_count(unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) }),
        Target::File(open, offset) => match &open.claims {
            Some(claims) => read_claimed(claims, &open.file, buf, offset, lpBuffer as u64),
            None => {
                let _reading = jaxe_probe::waiting(jaxe_probe::Wait::Io, 0, 0);
                win32(match offset {
                    Some(offset) => open.file.read_at(buf, offset),
                    None => (&open.file).read(buf),
                })
            }
        },
    };
    unsafe { transfer(hFile, lpOverlapped, lpNumberOfBytesRead, len > 0, read) }
}

/// `ReadFile` of a claimed file at `offset`, or else at the file position, which then moves past
/// the bytes served, into `buf` (the title's buffer at `destination`): the watchers plan the read,
/// then see and may edit its bytes. Returns the count served, or the Win32 error: a disk error as
/// for any file, `ERROR_READ_FAULT` when a watcher fails the read. Reading at or past the end is
/// not an error here; the watchers decide what is served.
fn read_claimed(
    claims: &file_hooks::Claims,
    mut file: &File,
    buf: &mut [u8],
    offset: Option<u64>,
    destination: u64,
) -> Result<usize, u32> {
    let start = match offset {
        Some(offset) => offset,
        None => win32(file.stream_position())?,
    };
    let asked = buf.len();
    let read = file_hooks::Read {
        kind: file_hooks::ReadKind::ReadFile,
        compression: 0,
        offset: start,
        source_size: asked as u64,
        destination_size: asked as u64,
        destination,
        name: "",
    };
    let (plan, cookies) = claims.before(&read);
    let wanted = match plan {
        file_hooks::Plan::AsUsual => asked,
        file_hooks::Plan::Prefix(n) => n.min(asked),
        file_hooks::Plan::Skip => 0,
    };
    let mut filled = 0;
    {
        let _reading = jaxe_probe::waiting(jaxe_probe::Wait::Io, 0, 0);
        while filled < wanted {
            match file.read_at(&mut buf[filled..wanted], start + filled as u64) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io_error_to_win32(&e)),
            }
        }
    }
    // The title's buffer may hold old bytes: the watchers see zeros past what the file filled.
    buf[filled..].fill(0);
    let served = claims
        .after(&read, buf, filled, &cookies)
        .ok_or(ERROR_READ_FAULT)?;
    if offset.is_none() {
        win32(file.seek(SeekFrom::Start(start + served as u64)))?;
    }
    Ok(served)
}

/// # Safety
/// `lpBuffer` must be readable for `nNumberOfBytesToWrite` bytes; non-null
/// `lpNumberOfBytesWritten` and `lpOverlapped` must be valid writable pointers.
pub unsafe extern "win64" fn WriteFile(
    hFile: HANDLE,
    lpBuffer: *const c_void,
    nNumberOfBytesToWrite: u32,
    lpNumberOfBytesWritten: *mut u32,
    lpOverlapped: *mut OVERLAPPED,
) -> BOOL {
    if !unsafe { start_transfer(lpNumberOfBytesWritten, lpBuffer, nNumberOfBytesToWrite) } {
        return 0;
    }
    let len = nNumberOfBytesToWrite as usize;
    // SAFETY: caller promises `lpBuffer` is readable for `len` bytes.
    let buf = if len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(lpBuffer.cast::<u8>(), len) }
    };
    let write = |target: Target<'_>| match target {
        // SAFETY: valid POSIX stdio fd and readable buffer.
        Target::Std(fd) => fd_count(unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) }),
        // Win32 convention: Offset == 0xFFFF_FFFF_FFFF_FFFF appends to EOF.
        Target::File(open, Some(u64::MAX)) => {
            let end = win32(open.file.metadata())?.len();
            win32(open.file.write_at(buf, end))
        }
        Target::File(open, Some(offset)) => win32(open.file.write_at(buf, offset)),
        Target::File(open, None) => win32((&open.file).write(buf)),
    };
    unsafe { transfer(hFile, lpOverlapped, lpNumberOfBytesWritten, false, write) }
}

/// # Safety
/// Non-null `lpNewFilePointer` must be writable.
pub unsafe extern "win64" fn SetFilePointerEx(
    hFile: HANDLE,
    liDistanceToMove: i64,
    lpNewFilePointer: *mut i64,
    dwMoveMethod: u32,
) -> BOOL {
    succeeded(open_handle(hFile).and_then(|open| {
        let seek = match dwMoveMethod {
            FILE_BEGIN if liDistanceToMove < 0 => return Err(ERROR_INVALID_PARAMETER),
            FILE_BEGIN => SeekFrom::Start(liDistanceToMove as u64),
            FILE_CURRENT => SeekFrom::Current(liDistanceToMove),
            FILE_END => SeekFrom::End(liDistanceToMove),
            _ => return Err(ERROR_INVALID_PARAMETER),
        };
        let pos = win32((&open.file).seek(seek))?;
        // SAFETY: caller's promise.
        unsafe { put(lpNewFilePointer, pos as i64) };
        Ok(())
    }))
}

/// # Safety
/// Non-null `lpDistanceToMoveHigh` must be readable and writable.
pub unsafe extern "win64" fn SetFilePointer(
    hFile: HANDLE,
    lDistanceToMove: i32,
    lpDistanceToMoveHigh: *mut i32,
    dwMoveMethod: u32,
) -> u32 {
    let dist = if lpDistanceToMoveHigh.is_null() {
        i64::from(lDistanceToMove)
    } else {
        // SAFETY: caller's promise.
        let hi = unsafe { *lpDistanceToMoveHigh };
        (i64::from(hi) << 32) | i64::from(lDistanceToMove as u32)
    };
    let mut new_pos = 0i64;
    // SAFETY: `new_pos` is a valid local pointer.
    if unsafe { SetFilePointerEx(hFile, dist, &mut new_pos, dwMoveMethod) } == 0 {
        return INVALID_SET_FILE_POINTER;
    }
    // SAFETY: caller's promise.
    unsafe { put(lpDistanceToMoveHigh, (new_pos >> 32) as i32) };
    new_pos as u32
}

fn handle_metadata(handle: HANDLE) -> Result<(Arc<OpenFile>, Metadata), u32> {
    let open = open_handle(handle)?;
    let meta = win32(open.file.metadata())?;
    Ok((open, meta))
}

/// # Safety
/// `lpFileSize` must be a valid writable pointer.
pub unsafe extern "win64" fn GetFileSizeEx(hFile: HANDLE, lpFileSize: *mut i64) -> BOOL {
    if lpFileSize.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    succeeded(handle_metadata(hFile).map(|(_, meta)| unsafe { *lpFileSize = meta.len() as i64 }))
}

/// # Safety
/// Non-null `lpFileSizeHigh` must be writable.
pub unsafe extern "win64" fn GetFileSize(hFile: HANDLE, lpFileSizeHigh: *mut u32) -> u32 {
    let mut size = 0i64;
    // SAFETY: `size` is a valid local pointer.
    if unsafe { GetFileSizeEx(hFile, &mut size) } == 0 {
        return INVALID_FILE_SIZE;
    }
    // SAFETY: caller's promise.
    unsafe { put(lpFileSizeHigh, ((size as u64) >> 32) as u32) };
    size as u32
}

/// # Safety
/// `hFile` must be a valid handle (or invalid, which returns 0).
pub unsafe extern "win64" fn FlushFileBuffers(hFile: HANDLE) -> BOOL {
    succeeded(open_handle(hFile).and_then(|open| win32(open.file.sync_all())))
}

/// # Safety
/// `hFile` must be a valid handle (or invalid, which returns 0).
pub unsafe extern "win64" fn SetEndOfFile(hFile: HANDLE) -> BOOL {
    succeeded(open_handle(hFile).and_then(|open| {
        let pos = win32((&open.file).stream_position())?;
        win32(open.file.set_len(pos))
    }))
}

fn file_kind(handle: HANDLE) -> Result<libc::mode_t, u32> {
    let open = get_file(handle);
    let fd = std_fd(handle)
        .or(open.as_ref().map(|open| open.file.as_raw_fd()))
        .ok_or(ERROR_INVALID_HANDLE)?;
    // SAFETY: valid fd and zeroed stat buffer.
    let mut st: libc::stat = unsafe { core::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(last_os_error());
    }
    Ok(st.st_mode & libc::S_IFMT)
}

/// # Safety
/// `hFile` must be a valid handle (or invalid, which returns `FILE_TYPE_UNKNOWN`).
pub unsafe extern "win64" fn GetFileType(hFile: HANDLE) -> u32 {
    let kind = file_kind(hFile).map(|kind| match kind {
        libc::S_IFREG | libc::S_IFDIR => FILE_TYPE_DISK,
        libc::S_IFCHR => FILE_TYPE_CHAR,
        libc::S_IFIFO | libc::S_IFSOCK => FILE_TYPE_PIPE,
        _ => FILE_TYPE_UNKNOWN,
    });
    report(kind, FILE_TYPE_UNKNOWN)
}

/// # Safety
/// Non-null output pointers must be writable.
pub unsafe extern "win64" fn GetFileTime(
    hFile: HANDLE,
    lpCreationTime: *mut FILETIME,
    lpLastAccessTime: *mut FILETIME,
    lpLastWriteTime: *mut FILETIME,
) -> BOOL {
    succeeded(handle_metadata(hFile).map(|(_, meta)| {
        let (c, a, m) = metadata_times(&meta);
        // SAFETY: caller's promise for each non-null pointer.
        unsafe {
            put(lpCreationTime, c);
            put(lpLastAccessTime, a);
            put(lpLastWriteTime, m);
        }
    }))
}

fn set_times(file: &File, times: [Option<FILETIME>; 2]) -> Result<(), u32> {
    let omit = libc::timespec {
        tv_sec: 0,
        tv_nsec: libc::UTIME_OMIT,
    };
    let times = times.map(|time| time.map_or(omit, filetime_to_timespec));
    // SAFETY: valid fd and 2-element timespec array.
    if unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) } != 0 {
        return Err(last_os_error());
    }
    Ok(())
}

/// # Safety
/// Non-null timestamp pointers must be readable.
pub unsafe extern "win64" fn SetFileTime(
    hFile: HANDLE,
    _lpCreationTime: *const FILETIME,
    lpLastAccessTime: *const FILETIME,
    lpLastWriteTime: *const FILETIME,
) -> BOOL {
    succeeded(open_handle(hFile).and_then(|open| {
        // SAFETY: caller's promise for non-null pointers.
        let times = unsafe { [lpLastAccessTime.as_ref(), lpLastWriteTime.as_ref()] };
        set_times(&open.file, times.map(|time| time.copied()))
    }))
}

/// # Safety
/// `lpFileInformation` must be a valid writable pointer.
pub unsafe extern "win64" fn GetFileInformationByHandle(
    hFile: HANDLE,
    lpFileInformation: *mut BY_HANDLE_FILE_INFORMATION,
) -> BOOL {
    if lpFileInformation.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    succeeded(handle_metadata(hFile).map(|(open, meta)| {
        let data = attribute_data(&meta, open.path.file_name());
        let ino = meta.ino();
        // SAFETY: caller's promise.
        unsafe {
            *lpFileInformation = BY_HANDLE_FILE_INFORMATION {
                dwFileAttributes: data.dwFileAttributes,
                ftCreationTime: data.ftCreationTime,
                ftLastAccessTime: data.ftLastAccessTime,
                ftLastWriteTime: data.ftLastWriteTime,
                dwVolumeSerialNumber: meta.dev() as u32,
                nFileSizeHigh: data.nFileSizeHigh,
                nFileSizeLow: data.nFileSizeLow,
                nNumberOfLinks: meta.nlink() as u32,
                nFileIndexHigh: (ino >> 32) as u32,
                nFileIndexLow: ino as u32,
            };
        }
    }))
}

unsafe fn write_info<T: Copy>(out: *mut c_void, room: usize, info: T) -> Result<(), u32> {
    if room < size_of::<T>() {
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    unsafe { out.cast::<T>().write_unaligned(info) };
    Ok(())
}

unsafe fn read_info<T: Copy>(info: *const c_void, room: usize) -> Result<T, u32> {
    if room < size_of::<T>() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(unsafe { info.cast::<T>().read_unaligned() })
}

/// # Safety
/// `lpFileInformation` must be writable for `dwBufferSize` bytes.
pub unsafe extern "win64" fn GetFileInformationByHandleEx(
    hFile: HANDLE,
    FileInformationClass: i32,
    lpFileInformation: *mut c_void,
    dwBufferSize: u32,
) -> BOOL {
    if lpFileInformation.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let room = dwBufferSize as usize;
    let written = handle_metadata(hFile).and_then(|(open, meta)| match FileInformationClass {
        FileBasicInfo => {
            let (c, a, m) = metadata_times(&meta);
            let info = FILE_BASIC_INFO {
                CreationTime: c.ticks() as i64,
                LastAccessTime: a.ticks() as i64,
                LastWriteTime: m.ticks() as i64,
                ChangeTime: m.ticks() as i64,
                FileAttributes: metadata_attributes(&meta, open.path.file_name()),
            };
            unsafe { write_info(lpFileInformation, room, info) }
        }
        FileStandardInfo => {
            let info = FILE_STANDARD_INFO {
                AllocationSize: (meta.blocks() * 512) as i64,
                EndOfFile: if meta.is_dir() { 0 } else { meta.len() as i64 },
                NumberOfLinks: meta.nlink() as u32,
                DeletePending: u8::from(open.delete_on_close.load(Ordering::Acquire)),
                Directory: u8::from(meta.is_dir()),
            };
            unsafe { write_info(lpFileInformation, room, info) }
        }
        FileNameInfo => {
            let utf16: Vec<u16> = host_to_win_path(&open.path).encode_utf16().collect();
            let byte_len = utf16.len() * 2;
            if room >= 4 {
                // SAFETY: buffer has at least 4 bytes for the length field.
                unsafe { *lpFileInformation.cast::<u32>() = byte_len as u32 };
            }
            if room < 4 + byte_len {
                return Err(ERROR_MORE_DATA);
            }
            // SAFETY: buffer has `4 + byte_len` writable bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    utf16.as_ptr(),
                    lpFileInformation.cast::<u8>().add(4).cast::<u16>(),
                    utf16.len(),
                );
            }
            Ok(())
        }
        _ => Err(ERROR_INVALID_PARAMETER),
    });
    succeeded(written)
}

/// # Safety
/// `lpFileInformation` must be readable for `dwBufferSize` bytes.
pub unsafe extern "win64" fn SetFileInformationByHandle(
    hFile: HANDLE,
    FileInformationClass: i32,
    lpFileInformation: *const c_void,
    dwBufferSize: u32,
) -> BOOL {
    if lpFileInformation.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let room = dwBufferSize as usize;
    let set = open_handle(hFile).and_then(|open| match FileInformationClass {
        FileDispositionInfo => {
            let info: FILE_DISPOSITION_INFO = unsafe { read_info(lpFileInformation, room) }?;
            open.delete_on_close
                .store(info.DeleteFile != 0, Ordering::Release);
            Ok(())
        }
        FileEndOfFileInfo => {
            let info: FILE_END_OF_FILE_INFO = unsafe { read_info(lpFileInformation, room) }?;
            if info.EndOfFile < 0 {
                return Err(ERROR_INVALID_PARAMETER);
            }
            win32(open.file.set_len(info.EndOfFile as u64))
        }
        FileBasicInfo => {
            let info: FILE_BASIC_INFO = unsafe { read_info(lpFileInformation, room) }?;
            let time = |ticks: i64| (ticks > 0).then(|| FILETIME::from_ticks(ticks as u64));
            let times = [time(info.LastAccessTime), time(info.LastWriteTime)];
            set_times(&open.file, times)
        }
        _ => Err(ERROR_INVALID_PARAMETER),
    });
    succeeded(set)
}

fn change(path: &str, mode: ResolveMode, op: impl FnOnce(&Path) -> Result<(), u32>) -> BOOL {
    let changed = resolve_path(path, mode).and_then(|host| {
        op(&host)?;
        invalidate_parent_cache(&host);
        Ok(())
    });
    succeeded(changed)
}

path_pair!(DeleteFileW, DeleteFileA(path) -> BOOL, 0 =>
    change(&path, ResolveMode::Existing, |host| win32(std::fs::remove_file(host))));

path_pair!(CreateDirectoryW, CreateDirectoryA(path; _security: *const c_void) -> BOOL, 0 =>
    change(&path, ResolveMode::Create, |host| win32(std::fs::create_dir(host))));

fn remove_dir_inner(host: &Path) -> Result<(), u32> {
    win32(std::fs::remove_dir(host))?;
    dir_cache().remove(host);
    Ok(())
}

path_pair!(RemoveDirectoryW, RemoveDirectoryA(path) -> BOOL, 0 =>
    change(&path, ResolveMode::Existing, remove_dir_inner));

// A temporary sibling in the title's storage can be on a different filesystem from the
// settings shadow. Stage beside the destination so replacing it still publishes a whole file.
fn rename_with_shadow(src: &Path, dst: &Path, shadow: Option<&Shadow>) -> io::Result<()> {
    match std::fs::rename(src, dst) {
        Err(e) if e.raw_os_error() == Some(libc::EXDEV)
            && shadow.is_some_and(|s| src == s.copy || dst == s.copy)
            && src.is_file() => {
            let Some(dir) = dst.parent() else { return Err(e);
            };
            let mut staged = tempfile::NamedTempFile::new_in(dir)?;
            io::copy(&mut File::open(src)?, staged.as_file_mut())?;
            staged.persist(dst).map_err(|err| err.error)?;
            std::fs::remove_file(src)
        }
        result => result,
    }
}

fn change_pair(from: &str, to: &str, op: impl FnOnce(&Path, &Path) -> Result<(), u32>) -> BOOL {
    match resolve_path(from, ResolveMode::Existing) {
        Ok(src) => change(to, ResolveMode::Create, |dst| op(&src, dst)),
        Err(code) => succeeded(Err(code)),
    }
}

fn move_file_inner(from: &str, to: &str, flags: u32) -> BOOL {
    change_pair(from, to, |src, dst| {
        if flags & MOVEFILE_REPLACE_EXISTING == 0 && dst.symlink_metadata().is_ok() && src != dst {
            return Err(ERROR_ALREADY_EXISTS);
        }
        match rename_with_shadow(src, dst, SHADOW.get()) {
            Err(e)
                if e.raw_os_error() == Some(libc::EXDEV) && flags & MOVEFILE_COPY_ALLOWED != 0 =>
            {
                win32(std::fs::copy(src, dst))?;
                let _ = std::fs::remove_file(src);
            }
            result => win32(result)?,
        }
        invalidate_parent_cache(src);
        Ok(())
    })
}

path_pair!(MoveFileExW, MoveFileExA(from, to; flags: u32) -> BOOL, 0 => move_file_inner(&from, &to, flags));

path_pair!(MoveFileW, MoveFileA(from, to) -> BOOL, 0 => move_file_inner(&from, &to, MOVEFILE_COPY_ALLOWED));

fn copy_file_inner(from: &str, to: &str, fail_if_exists: bool) -> BOOL {
    change_pair(from, to, |src, dst| {
        if fail_if_exists && dst.symlink_metadata().is_ok() {
            return Err(ERROR_FILE_EXISTS);
        }
        // A file onto itself (or a hard link of it): `std::fs::copy` would
        // truncate it first. Wine (`copy_file`) refuses it as a sharing violation.
        if let (Ok(s), Ok(d)) = (std::fs::metadata(src), std::fs::metadata(dst))
            && (s.dev(), s.ino()) == (d.dev(), d.ino())
        {
            return Err(ERROR_SHARING_VIOLATION);
        }
        win32(std::fs::copy(src, dst)).map(drop)
    })
}

path_pair!(CopyFileW, CopyFileA(from, to; exclusive: BOOL) -> BOOL, 0 => copy_file_inner(&from, &to, exclusive != 0));

#[repr(C)]
#[derive(Clone, Copy)]
pub struct COPYFILE2_EXTENDED_PARAMETERS {
    pub dwSize: u32,
    pub dwCopyFlags: u32,
    pub pfCancel: *mut BOOL,
    pub pProgressRoutine: *const c_void,
    pub pvCallbackContext: *mut c_void,
}

impl Default for COPYFILE2_EXTENDED_PARAMETERS {
    fn default() -> Self {
        // SAFETY: plain integers and raw pointers; all-zero is valid.
        unsafe { core::mem::zeroed() }
    }
}

pub fn hresult_from_win32(code: u32) -> i32 {
    if code == 0 {
        0
    } else {
        ((code & 0xFFFF) | 0x8007_0000) as i32
    }
}

/// Native `CopyFile2`: [`CopyFileW`] with `COPY_FILE_FAIL_IF_EXISTS` from the
/// parameters, as an `HRESULT` (`S_OK`, or `HRESULT_FROM_WIN32` of the last
/// error). As Wine (`copy_file`), the progress routine is never called, the
/// cancel flag never read, and the other copy flags are ignored.
/// # Safety
/// `pwszExistingFileName` and `pwszNewFileName` must be null or NUL-terminated
/// UTF-16; `pExtendedParameters` null or readable.
pub unsafe extern "win64" fn CopyFile2(
    pwszExistingFileName: *const u16,
    pwszNewFileName: *const u16,
    pExtendedParameters: *const COPYFILE2_EXTENDED_PARAMETERS,
) -> i32 {
    let flags = if pExtendedParameters.is_null() {
        0
    } else {
        // SAFETY: caller's promise.
        unsafe { pExtendedParameters.read_unaligned() }.dwCopyFlags
    };
    // SAFETY: caller's promise.
    let (Some(from), Some(to)) = (unsafe { wide_to_string(pwszExistingFileName) }, unsafe {
        wide_to_string(pwszNewFileName)
    }) else {
        return fail(ERROR_INVALID_PARAMETER, hresult_from_win32(ERROR_INVALID_PARAMETER));
    };
    if copy_file_inner(&from, &to, flags & COPY_FILE_FAIL_IF_EXISTS != 0) != 0 {
        0
    } else {
        hresult_from_win32(last_error())
    }
}

/// `lpFileName`. Never replaces (`ERROR_ALREADY_EXISTS`, as Windows); a
/// directory cannot be linked (`ERROR_ACCESS_DENIED`). The security
/// attributes are ignored.
/// # Safety
/// `lpFileName` and `lpExistingFileName` must be null or NUL-terminated UTF-16.
pub unsafe extern "win64" fn CreateHardLinkW(
    lpFileName: *const u16,
    lpExistingFileName: *const u16,
    _lpSecurityAttributes: *const c_void,
) -> BOOL {
    // SAFETY: caller's promise.
    let (Some(new), Some(existing)) = (unsafe { wide_to_string(lpFileName) }, unsafe {
        wide_to_string(lpExistingFileName)
    }) else {
        // Wine: a path that does not convert is `ERROR_PATH_NOT_FOUND`.
        return fail(ERROR_PATH_NOT_FOUND, 0);
    };
    change_pair(&existing, &new, |src, dst| {
        win32(std::fs::hard_link(src, dst))
    })
}

/// Where a symbolic link to the Windows path `target` points on Linux: a
/// relative target stays relative (`\` made `/`), as Wine keeps it; an
/// absolute one is resolved, or, if it does not exist (Windows allows a
/// dangling link), mapped component by component without the lookup.
fn symlink_target(target: &str) -> Result<PathBuf, u32> {
    if drive_letter(target).is_none() && !target.starts_with(['\\', '/']) {
        return Ok(PathBuf::from(target.replace('\\', "/")));
    }
    if let Ok(path) = resolve_path(target, ResolveMode::Existing) {
        return Ok(path);
    }
    lexical_path(target)
}

/// Native `CreateSymbolicLinkW`: `symlink(2)` at `lpSymlinkFileName` to
/// `lpTargetFileName`. Returns a `BOOLEAN`. `SYMBOLIC_LINK_FLAG_DIRECTORY`
/// and `SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE` are accepted (a Linux
/// link has no kind and needs no privilege); other flags are ignored, as
/// Wine does. An existing name is `ERROR_ALREADY_EXISTS`.
/// # Safety
/// `lpSymlinkFileName` and `lpTargetFileName` must be null or NUL-terminated
/// UTF-16.
pub unsafe extern "win64" fn CreateSymbolicLinkW(
    lpSymlinkFileName: *const u16,
    lpTargetFileName: *const u16,
    _dwFlags: u32,
) -> u8 {
    // SAFETY: caller's promise.
    let (Some(link), Some(target)) = (unsafe { wide_to_string(lpSymlinkFileName) }, unsafe {
        wide_to_string(lpTargetFileName)
    }) else {
        return fail(ERROR_PATH_NOT_FOUND, 0);
    };
    let linked = change(&link, ResolveMode::Create, |at| {
        win32(std::os::unix::fs::symlink(symlink_target(&target)?, at))
    });
    linked as u8
}

/// one `ERROR_INVALID_HANDLE`. As Wine, a null `lpMode` changes nothing and
/// succeeds, and the collection count and timeout are ignored.
/// # Safety
/// `lpMode` must be null or readable.
pub unsafe extern "win64" fn SetNamedPipeHandleState(
    hNamedPipe: HANDLE,
    lpMode: *const u32,
    _lpMaxCollectionCount: *const u32,
    _lpCollectDataTimeout: *const u32,
) -> BOOL {
    if lpMode.is_null() {
        return 1;
    }
    // SAFETY: caller's promise.
    let mode = unsafe { lpMode.read_unaligned() };
    match file_kind(hNamedPipe) {
        // `PIPE_READMODE_BYTE | PIPE_WAIT` is 0: the one mode our pipes have.
        Ok(libc::S_IFIFO | libc::S_IFSOCK) if mode == 0 => return 1,
        Ok(_) => set_last_error(ERROR_INVALID_PARAMETER),
        Err(code) => set_last_error(code),
    }
    0
}

/// # Safety
/// `lpNamedPipeName` must be null or NUL-terminated UTF-16.
pub unsafe extern "win64" fn WaitNamedPipeW(lpNamedPipeName: *const u16, _nTimeOut: u32) -> BOOL {
    // SAFETY: caller's promise.
    let Some(name) = (unsafe { wide_to_string(lpNamedPipeName) }) else {
        return fail(ERROR_PATH_NOT_FOUND, 0);
    };
    let lower = name.to_ascii_lowercase();
    let is_pipe = [r"\\.\pipe\", r"\\?\pipe\"]
        .iter()
        .any(|prefix| lower.starts_with(prefix));
    set_last_error(if is_pipe {
        ERROR_FILE_NOT_FOUND
    } else {
        ERROR_PATH_NOT_FOUND
    });
    0
}

fn host_metadata(path: &str) -> Result<(PathBuf, Metadata), u32> {
    let host = resolve_path(path, ResolveMode::Existing)?;
    let meta = win32(std::fs::metadata(&host))?;
    Ok((host, meta))
}

path_pair!(GetFileAttributesW, GetFileAttributesA(path) -> u32, INVALID_FILE_ATTRIBUTES => report(
    host_metadata(&path).map(|(host, meta)| metadata_attributes(&meta, host.file_name())),
    INVALID_FILE_ATTRIBUTES,
));

fn get_attrs_ex_inner(path: &str, level: i32, out: *mut WIN32_FILE_ATTRIBUTE_DATA) -> BOOL {
    if level != GetFileExInfoStandard || out.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let data = host_metadata(path).map(|(host, meta)| attribute_data(&meta, host.file_name()));
    // SAFETY: caller guarantees `out` is writable.
    succeeded(data.map(|data| unsafe { *out = data }))
}

path_pair!(GetFileAttributesExW, GetFileAttributesExA(path; level: i32, out: *mut c_void) -> BOOL, 0 =>
    get_attrs_ex_inner(&path, level, out.cast()));

fn set_attrs_inner(path: &str, attributes: u32) -> BOOL {
    succeeded(host_metadata(path).and_then(|(host, meta)| {
        if meta.is_dir() {
            return Ok(());
        }
        let mut perms = meta.permissions();
        let mode = perms.mode();
        let new_mode = if attributes & FILE_ATTRIBUTE_READONLY != 0 {
            mode & !0o222
        } else {
            mode | 0o200
        };
        perms.set_mode(new_mode);
        win32(std::fs::set_permissions(&host, perms))
    }))
}

path_pair!(SetFileAttributesW, SetFileAttributesA(path; attributes: u32) -> BOOL, 0 => set_attrs_inner(&path, attributes));

pub fn disk_space(dir: &Path) -> Result<(u64, u64, u64), u32> {
    let c_path = CString::new(dir.as_os_str().as_bytes()).ok().ok_or(ERROR_INVALID_NAME)?;
    // SAFETY: NUL-terminated path and zeroed `statvfs` struct.
    let mut vfs: libc::statvfs = unsafe { core::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut vfs) } != 0 {
        return Err(last_os_error());
    }
    let frsize = if vfs.f_frsize > 0 {
        vfs.f_frsize
    } else {
        vfs.f_bsize
    };
    let avail = vfs.f_bavail.saturating_mul(frsize);
    let total = vfs.f_blocks.saturating_mul(frsize);
    let free = vfs.f_bfree.saturating_mul(frsize);
    Ok((avail, total, free))
}

fn disk_dir(path: Option<&str>) -> Result<PathBuf, u32> {
    match path {
        Some(path) => resolve_path(path, ResolveMode::Existing),
        None => win32(std::env::current_dir()),
    }
}

fn disk_free_ex_inner(
    path: Option<&str>,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> BOOL {
    let space = disk_dir(path).and_then(|dir| disk_space(&dir));
    // SAFETY: caller promises non-null output pointers are writable.
    succeeded(space.map(|(a, t, f)| unsafe {
        put(available, a);
        put(total, t);
        put(free, f);
    }))
}

path_pair!(GetDiskFreeSpaceExW, GetDiskFreeSpaceExA(path; available: *mut u64, total: *mut u64, free: *mut u64) -> BOOL =>
    disk_free_ex_inner(path.as_deref(), available, total, free));

/// # Safety
/// `lpRootPathName` must be null or NUL-terminated UTF-16; non-null outputs
/// must be writable.
pub unsafe extern "win64" fn GetDiskFreeSpaceW(
    lpRootPathName: *const u16,
    lpSectorsPerCluster: *mut u32,
    lpBytesPerSector: *mut u32,
    lpNumberOfFreeClusters: *mut u32,
    lpTotalNumberOfClusters: *mut u32,
) -> BOOL {
    // SAFETY: caller's promise.
    let path = unsafe { wide_to_string(lpRootPathName) };
    let space =
        disk_dir(path.as_deref()).and_then(|dir| disk_space(&dir).ok().ok_or(ERROR_PATH_NOT_FOUND));
    const BYTES_PER_SECTOR: u32 = 512;
    const SECTORS_PER_CLUSTER: u32 = 8; // 4 KiB clusters
    let cluster = u64::from(BYTES_PER_SECTOR) * u64::from(SECTORS_PER_CLUSTER);
    let clusters = |bytes: u64| (bytes / cluster).min(u64::from(u32::MAX)) as u32;
    // SAFETY: caller promises non-null outputs are writable.
    succeeded(space.map(|(avail, total, _)| unsafe {
        put(lpSectorsPerCluster, SECTORS_PER_CLUSTER);
        put(lpBytesPerSector, BYTES_PER_SECTOR);
        put(lpNumberOfFreeClusters, clusters(avail));
        put(lpTotalNumberOfClusters, clusters(total));
    }))
}

/// # Safety
/// None needed; `unsafe` matches `windows-sys`.
pub unsafe extern "win64" fn GetLogicalDrives() -> u32 {
    logical_drives_mask()
}

unsafe fn full_path_name<T: Text>(
    name: *const T,
    cap: u32,
    buf: *mut T,
    file_part: *mut *mut T,
) -> u32 {
    let Some(raw) = (unsafe { read_text(name) }) else {
        return fail(ERROR_INVALID_PARAMETER, 0);
    };
    let host = resolve_path(&raw, ResolveMode::Create)
        .or_else(|error| match size_of::<T>() {
            1 => Err(error),
            _ => lexical_path(&raw),
        })
        .unwrap_or_else(|_| PathBuf::from(&raw));
    let full = host_to_win_path(&host);
    let written = write_text(&full, buf, cap);
    if !file_part.is_null() && !buf.is_null() && written < cap {
        let part_ptr = full
            .rfind('\\')
            .filter(|&i| i + 1 < full.len())
            .map_or(std::ptr::null_mut(), |i| unsafe {
                buf.add(T::encode(&full[..=i]).len())
            });
        unsafe { *file_part = part_ptr };
    }
    set_last_error(ERROR_SUCCESS);
    written
}

text_pair!(GetFullPathNameW: u16, GetFullPathNameA: c_char =>
    full_path_name(name: *const T, cap: u32, buf: *mut T, file_part: *mut *mut T) -> u32);

/// # Safety
/// `lpszFilePath` must be writable for `cchFilePath` UTF-16 code units.
pub unsafe extern "win64" fn GetFinalPathNameByHandleW(
    hFile: HANDLE,
    lpszFilePath: *mut u16,
    cchFilePath: u32,
    _dwFlags: u32,
) -> u32 {
    let Some(open) = get_file(hFile) else {
        return fail(ERROR_INVALID_HANDLE, 0);
    };
    let canon = std::fs::canonicalize(&open.path).unwrap_or_else(|_| open.path.clone());
    let full = format!(r"\\?\{}", host_to_win_path(&canon));
    set_last_error(ERROR_SUCCESS);
    write_text(&full, lpszFilePath, cchFilePath)
}

/// # Safety
/// `lpBuffer` must be writable for `nBufferLength` UTF-16 code units.
pub unsafe extern "win64" fn GetTempPathW(nBufferLength: u32, lpBuffer: *mut u16) -> u32 {
    let path = if drive_root('T').is_some() {
        r"T:\".to_owned()
    } else {
        let mut s = host_to_win_path(&std::env::temp_dir());
        if !s.ends_with('\\') {
            s.push('\\');
        }
        s
    };
    set_last_error(ERROR_SUCCESS);
    write_text(&path, lpBuffer, nBufferLength)
}

unsafe fn current_directory<T: Text>(cap: u32, buf: *mut T) -> u32 {
    let cwd = win32(std::env::current_dir());
    let written = cwd.map(|dir| write_text(&host_to_win_path(&dir), buf, cap));
    report(written, 0)
}

text_pair!(GetCurrentDirectoryW: u16, GetCurrentDirectoryA: c_char =>
    current_directory(cap: u32, buf: *mut T) -> u32);

path_pair!(SetCurrentDirectoryW, SetCurrentDirectoryA(path) -> BOOL, 0 => {
    let host = resolve_path(&path, ResolveMode::Existing);
    succeeded(host.and_then(|host| win32(std::env::set_current_dir(host))))
});

fn start_find(pattern_path: &str) -> Result<FindHandle, u32> {
    find_with(pattern_path, SHADOW.get())
}

fn find_with(pattern_path: &str, shadow: Option<&Shadow>) -> Result<FindHandle, u32> {
    let (anchor, parts) = parse_win_path(pattern_path)?;
    let Some((pattern, dir_parts)) = parts.split_last() else {
        return Err(ERROR_FILE_NOT_FOUND);
    };

    let dir = walk(anchor, dir_parts).ok().ok_or(ERROR_PATH_NOT_FOUND)?;
    let rd = win32(std::fs::read_dir(&dir))?;
    let mut entries = Vec::new();
    for item in rd {
        let Ok(de) = item else {
            continue;
        };
        let name = de.file_name();
        let name_str = name.to_string_lossy();
        if !wildcard_matches(pattern, &name_str) {
            continue;
        }
        let metadata = match shadow {
            Some(shadow) if shadow.maps(&de.path()) => shadow.copy.metadata(),
            _ => de.metadata(),
        };
        if let Ok(meta) = metadata {
            entries.push(FindEntry { name, meta });
        }
    }
    if entries.is_empty() {
        return Err(ERROR_FILE_NOT_FOUND);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(FindHandle { entries, index: 0 })
}

unsafe fn find_first<T: Text>(name: *const T, data: *mut WIN32_FIND_DATA<T>) -> HANDLE {
    let path = (!data.is_null())
        .then(|| unsafe { read_text(name) })
        .flatten();
    let Some(path) = path else {
        return fail(ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE);
    };
    let found =
        start_find(&path).and_then(|mut find| find.next(unsafe { &mut *data }).map(|()| find));
    match found {
        Ok(find) => {
            set_last_error(ERROR_SUCCESS);
            register_handle(Arc::new(Mutex::new(find)), INVALID_HANDLE_VALUE)
        }
        Err(code) => {
            set_last_error(code);
            INVALID_HANDLE_VALUE
        }
    }
}

unsafe fn find_next<T: Text>(find: HANDLE, data: *mut WIN32_FIND_DATA<T>) -> BOOL {
    if data.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let find = get_find(find).ok_or(ERROR_INVALID_HANDLE);
    succeeded(find.and_then(|find| {
        let mut find = find.lock().unwrap_or_else(|e| e.into_inner());
        find.next(unsafe { &mut *data })
    }))
}

pub unsafe extern "win64" fn FindFirstFileW(name: *const u16, data: *mut WIN32_FIND_DATAW) -> HANDLE {
    unsafe { find_first(name, data) }
}

pub unsafe extern "win64" fn FindFirstFileA(name: *const c_char, data: *mut WIN32_FIND_DATAA) -> HANDLE {
    unsafe { find_first(name.cast(), data) }
}

/// # Safety
/// `lpFileName` must be null or NUL-terminated UTF-16; `lpFindFileData` must
/// point to a writable [`WIN32_FIND_DATAW`].
pub unsafe extern "win64" fn FindFirstFileExW(
    lpFileName: *const u16,
    _fInfoLevelId: i32,
    lpFindFileData: *mut c_void,
    _fSearchOp: i32,
    _lpSearchFilter: *const c_void,
    _dwAdditionalFlags: u32,
) -> HANDLE {
    // SAFETY: forwarded with caller's pointers.
    unsafe { FindFirstFileW(lpFileName, lpFindFileData.cast()) }
}

text_pair!(FindNextFileW: u16, FindNextFileA: u8 =>
    find_next(find: HANDLE, data: *mut WIN32_FIND_DATA<T>) -> BOOL);

/// # Safety
/// `hFindFile` must be a handle returned by `FindFirstFile*` (or invalid).
pub unsafe extern "win64" fn FindClose(hFindFile: HANDLE) -> BOOL {
    if get_find(hFindFile).is_none() {
        return fail(ERROR_INVALID_HANDLE, 0);
    }
    crate::sync::CloseHandle(hFindFile)
}

/// # Safety
/// `FileHandle` and `ExistingCompletionPort` must be valid handles, null, or
/// `INVALID_HANDLE_VALUE`.
pub unsafe extern "win64" fn CreateIoCompletionPort(
    FileHandle: HANDLE,
    ExistingCompletionPort: HANDLE,
    CompletionKey: usize,
    _NumberOfConcurrentThreads: u32,
) -> HANDLE {
    if FileHandle == INVALID_HANDLE_VALUE {
        if !ExistingCompletionPort.is_null() {
            return fail(ERROR_INVALID_PARAMETER, std::ptr::null_mut());
        }
        set_last_error(ERROR_SUCCESS);
        return register_handle(Iocp::new(), std::ptr::null_mut());
    }

    let Some(open) = get_file(FileHandle) else {
        return fail(ERROR_INVALID_HANDLE, std::ptr::null_mut());
    };
    let (port, handle) = if ExistingCompletionPort.is_null() {
        let port = Iocp::new();
        let h = register_handle(Arc::clone(&port), std::ptr::null_mut());
        if h.is_null() {
            return std::ptr::null_mut();
        }
        (port, h)
    } else {
        let Some(port) = get_iocp(ExistingCompletionPort) else {
            return fail(ERROR_INVALID_HANDLE, std::ptr::null_mut());
        };
        (port, ExistingCompletionPort)
    };
    *open.iocp.lock().unwrap_or_else(|e| e.into_inner()) = Some((port, CompletionKey));
    set_last_error(ERROR_SUCCESS);
    handle
}

/// # Safety
/// `CompletionPort` must be an IOCP handle; `lpOverlapped` is passed through
/// uninterpreted to `GetQueuedCompletionStatus`.
pub unsafe extern "win64" fn PostQueuedCompletionStatus(
    CompletionPort: HANDLE,
    dwNumberOfBytesTransferred: u32,
    dwCompletionKey: usize,
    lpOverlapped: *mut OVERLAPPED,
) -> BOOL {
    let Some(port) = get_iocp(CompletionPort) else {
        return fail(ERROR_INVALID_HANDLE, 0);
    };
    port.post(CompletionPacket {
        key: dwCompletionKey,
        overlapped: lpOverlapped,
        bytes: dwNumberOfBytesTransferred,
    });
    set_last_error(ERROR_SUCCESS);
    1
}

/// # Safety
/// `lpNumberOfBytesTransferred`, `lpCompletionKey`, and `lpOverlapped` must be
/// valid writable pointers.
pub unsafe extern "win64" fn GetQueuedCompletionStatus(
    CompletionPort: HANDLE,
    lpNumberOfBytesTransferred: *mut u32,
    lpCompletionKey: *mut usize,
    lpOverlapped: *mut *mut OVERLAPPED,
    dwMilliseconds: u32,
) -> BOOL {
    if lpNumberOfBytesTransferred.is_null() || lpCompletionKey.is_null() || lpOverlapped.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let packet = get_iocp(CompletionPort)
        .ok_or(ERROR_INVALID_HANDLE)
        .and_then(|port| port.pop(dwMilliseconds).ok_or(ERROR_WAIT_TIMEOUT));
    // SAFETY: caller's promise.
    unsafe {
        *lpOverlapped = packet
            .as_ref()
            .map_or(std::ptr::null_mut(), |pkt| pkt.overlapped);
        if let Ok(pkt) = &packet {
            *lpNumberOfBytesTransferred = pkt.bytes;
            *lpCompletionKey = pkt.key;
        }
    }
    succeeded(packet.map(drop))
}

/// # Safety
/// `lpCompletionPortEntries` must be writable for `ulCount` entries;
/// `ulNumEntriesRemoved` must be writable.
pub unsafe extern "win64" fn GetQueuedCompletionStatusEx(
    CompletionPort: HANDLE,
    lpCompletionPortEntries: *mut OVERLAPPED_ENTRY,
    ulCount: u32,
    ulNumEntriesRemoved: *mut u32,
    dwMilliseconds: u32,
    _fAlertable: BOOL,
) -> BOOL {
    if lpCompletionPortEntries.is_null() || ulNumEntriesRemoved.is_null() || ulCount == 0 {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let pkts = get_iocp(CompletionPort)
        .ok_or(ERROR_INVALID_HANDLE)
        .and_then(|port| {
            let pkts = port.pop_many(ulCount as usize, dwMilliseconds);
            if pkts.is_empty() {
                Err(ERROR_WAIT_TIMEOUT)
            } else {
                Ok(pkts)
            }
        });
    let removed = pkts.as_deref().unwrap_or_default();
    // SAFETY: caller promises `ulCount >= pkts.len()` writable entries.
    unsafe {
        for (i, pkt) in removed.iter().enumerate() {
            *lpCompletionPortEntries.add(i) = OVERLAPPED_ENTRY {
                lpCompletionKey: pkt.key,
                lpOverlapped: pkt.overlapped,
                Internal: STATUS_SUCCESS,
                dwNumberOfBytesTransferred: pkt.bytes,
            };
        }
        *ulNumEntriesRemoved = removed.len() as u32;
    }
    succeeded(pkts.map(drop))
}

/// Returns the result of an `OVERLAPPED` operation (our `pread`/`pwrite`
/// operations complete synchronously, so this reads `Internal`/`InternalHigh`).
/// # Safety
/// `lpOverlapped` must be readable; `lpNumberOfBytesTransferred` writable.
pub unsafe extern "win64" fn GetOverlappedResult(
    _hFile: HANDLE,
    lpOverlapped: *const OVERLAPPED,
    lpNumberOfBytesTransferred: *mut u32,
    _bWait: BOOL,
) -> BOOL {
    if lpOverlapped.is_null() || lpNumberOfBytesTransferred.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    // SAFETY: caller's promise.
    let ov = unsafe { &*lpOverlapped };
    // SAFETY: caller's promise.
    unsafe { *lpNumberOfBytesTransferred = ov.InternalHigh as u32 };
    if ov.Internal == STATUS_END_OF_FILE {
        return fail(ERROR_HANDLE_EOF, 0);
    }
    set_last_error(ERROR_SUCCESS);
    1
}

/// # Safety
/// Same as [`GetOverlappedResult`].
pub unsafe extern "win64" fn GetOverlappedResultEx(
    hFile: HANDLE,
    lpOverlapped: *const OVERLAPPED,
    lpNumberOfBytesTransferred: *mut u32,
    _dwMilliseconds: u32,
    _bAlertable: BOOL,
) -> BOOL {
    // SAFETY: forwarded with caller's pointers.
    unsafe { GetOverlappedResult(hFile, lpOverlapped, lpNumberOfBytesTransferred, 1) }
}

/// Native `CancelIo`: all `fs` I/O completes synchronously, so nothing is pending.
/// # Safety
/// `hFile` must be a valid handle (or invalid).
pub unsafe extern "win64" fn CancelIo(hFile: HANDLE) -> BOOL {
    succeeded(open_handle(hFile).map(drop))
}

/// Native `CancelIoEx`: no pending I/O to cancel -> `ERROR_NOT_FOUND` (matches Win32).
/// # Safety
/// `hFile` must be a valid handle (or invalid).
pub unsafe extern "win64" fn CancelIoEx(hFile: HANDLE, _lpOverlapped: *const OVERLAPPED) -> BOOL {
    set_last_error(match get_file(hFile) {
        Some(_) => ERROR_NOT_FOUND,
        None => ERROR_INVALID_HANDLE,
    });
    0
}

/// # Safety
/// None needed; `unsafe` matches `windows-sys`.
pub unsafe extern "win64" fn GetStdHandle(nStdHandle: u32) -> HANDLE {
    let Some(slot) = std_slot(nStdHandle) else {
        return fail(ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE);
    };
    match STD_OVERRIDES[slot].load(Ordering::Relaxed) {
        0 => *STD_HANDLES[slot] as HANDLE,
        overridden => overridden as HANDLE,
    }
}

/// # Safety
/// None needed; `unsafe` matches `windows-sys`.
pub unsafe extern "win64" fn SetStdHandle(nStdHandle: u32, handle: HANDLE) -> BOOL {
    let Some(slot) = std_slot(nStdHandle) else {
        return fail(ERROR_INVALID_PARAMETER, 0);
    };
    STD_OVERRIDES[slot].store(handle as usize, Ordering::Relaxed);
    1
}

/// # Safety
/// None needed; `unsafe` matches `windows-sys`.
pub unsafe extern "win64" fn AreFileApisANSI() -> BOOL {
    0
}

/// The host's standard streams are pipes/files, never a console: failing
/// `GetConsoleMode` is what steers CRTs to the file APIs.
///
/// # Safety
/// `mode` is null or writable.
pub unsafe extern "win64" fn GetConsoleMode(_handle: HANDLE, mode: *mut u32) -> BOOL {
    if mode.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    set_last_error(ERROR_INVALID_HANDLE);
    0
}

/// # Safety
/// None needed; `unsafe` matches `windows-sys`.
pub unsafe extern "win64" fn GetConsoleOutputCP() -> u32 {
    65001
}

/// # Safety
/// `buffer` holds `chars_to_write` UTF-16 units when non-null.
pub unsafe extern "win64" fn WriteConsoleW(
    handle: HANDLE,
    buffer: *const u16,
    chars_to_write: u32,
    chars_written: *mut u32,
    reserved: *mut c_void,
) -> BOOL {
    if !reserved.is_null() || (buffer.is_null() && chars_to_write > 0) {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    // SAFETY: the caller's promise.
    let units = if chars_to_write == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(buffer, chars_to_write as usize) }
    };
    let text = String::from_utf16_lossy(units);
    let to_error = handle == unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    let written = if to_error {
        io::stderr().lock().write_all(text.as_bytes())
    } else {
        io::stdout().lock().write_all(text.as_bytes())
    };
    match written {
        Ok(()) => {
            // SAFETY: the caller's promise.
            unsafe { put(chars_written, chars_to_write) };
            1
        }
        Err(_) => {
            set_last_error(ERROR_INVALID_HANDLE);
            0
        }
    }
}

/// # Safety
/// `buffer` holds `number_of_chars_to_read` UTF-16 units when non-null.
pub unsafe extern "win64" fn ReadConsoleW(
    _handle: HANDLE,
    buffer: *mut u16,
    number_of_chars_to_read: u32,
    number_of_chars_read: *mut u32,
    reserved: *mut c_void,
) -> BOOL {
    if !reserved.is_null() || buffer.is_null() {
        return fail(ERROR_INVALID_PARAMETER, 0);
    }
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => {
            // SAFETY: the caller's promise.
            unsafe { put(number_of_chars_read, 0) };
            0
        }
        Ok(_) => {
            if line.ends_with('\n') && !line.ends_with("\r\n") {
                line.insert(line.len() - 1, '\r');
            }
            let wide: Vec<u16> = line.encode_utf16().collect();
            let count = (number_of_chars_to_read as usize).min(wide.len());
            // SAFETY: the caller's promise.
            unsafe {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, count);
                put(number_of_chars_read, count as u32);
            }
            1
        }
    }
}

pub fn from_std_file(file: File, path: PathBuf) -> HANDLE {
    let is_dir = file.metadata().is_ok_and(|m| m.is_dir());
    let open = OpenFile {
        file,
        path,
        is_dir,
        delete_on_close: AtomicBool::new(false),
        iocp: Mutex::new(None),
        claims: None,
    };
    register_handle(Arc::new(open), INVALID_HANDLE_VALUE)
}

/// `CloseHandle` lives in [`crate::sync::resolve`] (N04) and closes all handles
/// registered here through N04's unified handle table.
/// A stable non-null token; the loader's search path is fixed (title dir,
/// then the ASI shadow folder), so directory additions change nothing.
///
/// # Safety
/// `dir` is null or a valid wide string; it is never read.
pub unsafe extern "win64" fn AddDllDirectory(_dir: *const u16) -> *mut c_void {
    std::ptr::NonNull::dangling().as_ptr()
}


fn ini_section_of(line: &str) -> Option<String> {
    let trimmed = line.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .map(|name| name.trim().to_string())
}

fn ini_key_of(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with([';', '#', '[']) {
        return None;
    }
    let sep = trimmed.find(['=', ':'])?;
    Some((trimmed[..sep].trim(), trimmed[sep + 1..].trim()))
}

/// What `GetPrivateProfileString` answers, without its last NUL: a value, or the names of a
/// section's keys or of the file's sections, each with a NUL after it.
fn profile_string(
    section: Option<&str>,
    key: Option<&str>,
    fallback: String,
    path: Option<&str>,
) -> String {
    let text = path
        .and_then(|path| resolve_path(path, ResolveMode::Existing).ok())
        .and_then(|resolved| std::fs::read(resolved).ok())
        .map(|bytes| narrow_text(&bytes))
        .unwrap_or_default();
    let mut names = String::new();
    let mut in_section = false;
    for line in text.lines() {
        if let Some(name) = ini_section_of(line) {
            match section {
                None => {
                    names.push_str(&name);
                    names.push('\0');
                }
                Some(section) => in_section = name.eq_ignore_ascii_case(section),
            }
        } else if in_section && let Some((name, found)) = ini_key_of(line) {
            match key {
                None => {
                    names.push_str(name);
                    names.push('\0');
                }
                Some(key) if name.eq_ignore_ascii_case(key) => {
                    return found.trim_matches('"').to_string();
                }
                Some(_) => {}
            }
        }
    }
    if section.is_some() && key.is_some() {
        fallback
    } else {
        names
    }
}

/// Copies what fits of `units` and a NUL after it; returns how many units came before the NUL.
/// A list of names that does not fit ends in two NULs, so that a walk over it finds its end.
///
/// # Safety
/// `out` is null or has room for `out_len` units.
unsafe fn copy_profile_string<T: Text>(units: &[T], names: bool, out: *mut T, out_len: u32) -> u32 {
    if out.is_null() {
        return 0;
    }
    let room = out_len as usize;
    let cut = names && room >= 2 && units.len() >= room;
    let count = unsafe { copy_text(units, out, room - usize::from(cut)) };
    if cut {
        unsafe { out.add(count + 1).write_unaligned(T::default()) };
    }
    count as u32
}

unsafe fn private_profile_string<T: Text>(
    section: *const T,
    key: *const T,
    default: *const T,
    out: *mut T,
    out_len: u32,
    file: *const T,
) -> u32 {
    let (section, key, fallback, path) = unsafe {
        (
            read_text(section),
            read_text(key),
            read_text(default).unwrap_or_default(),
            read_text(file),
        )
    };
    let found = profile_string(
        section.as_deref(),
        key.as_deref(),
        fallback,
        path.as_deref(),
    );
    let names = section.is_none() || key.is_none();
    unsafe { copy_profile_string(&T::encode(&found), names, out, out_len) }
}

text_pair!(GetPrivateProfileStringW: u16, GetPrivateProfileStringA: c_char =>
    private_profile_string(section: *const T, key: *const T, default: *const T, out: *mut T,
        out_len: u32, file: *const T) -> u32);

fn leading_integer(text: &str) -> u32 {
    let text = text.trim_start();
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (radix, digits) = match text.as_bytes() {
        [b'0', b'x', ..] => (16, &text[2..]),
        [b'0', b'o', ..] => (8, &text[2..]),
        [b'0', b'b', ..] => (2, &text[2..]),
        _ => (10, text),
    };
    let value = digits
        .chars()
        .map_while(|digit| digit.to_digit(radix))
        .fold(0u32, |sum, digit| sum.wrapping_mul(radix).wrapping_add(digit));
    if negative { value.wrapping_neg() } else { value }
}

/// # Safety
/// Wide pointers follow the `GetPrivateProfileIntW` contract.
pub unsafe extern "win64" fn GetPrivateProfileIntW(
    section: *const u16,
    key: *const u16,
    default: i32,
    file: *const u16,
) -> u32 {
    if section.is_null() || key.is_null() {
        return default as u32;
    }
    let empty = [0u16];
    let mut value = [0u16; 30];
    let count = unsafe {
        GetPrivateProfileStringW(
            section,
            key,
            empty.as_ptr(),
            value.as_mut_ptr(),
            value.len() as u32,
            file,
        )
    };
    if count == 0 {
        return default as u32;
    }
    leading_integer(&String::from_utf16_lossy(&value[..count as usize]))
}

path_pair!(WritePrivateProfileStringW, WritePrivateProfileStringA(section, key, value, path) -> BOOL =>
    write_profile_string(section, key, value, path));

fn write_profile_string(
    section: Option<String>,
    key: Option<String>,
    value: Option<String>,
    path: Option<String>,
) -> BOOL {
    let (Some(section), Some(path)) = (section, path) else {
        return fail(ERROR_INVALID_PARAMETER, 0);
    };
    let Ok(resolved) = resolve_path(&path, ResolveMode::Create) else {
        return fail(ERROR_FILE_NOT_FOUND, 0);
    };
    // Only a file that is not there starts empty.
    let bytes = match std::fs::read(&resolved) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => {
            return fail(ERROR_ACCESS_DENIED, 0);
        }
    };
    let text = narrow_text(&bytes);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let range = lines
        .iter()
        .position(|line| {
            ini_section_of(line).is_some_and(|name| name.eq_ignore_ascii_case(&section))
        })
        .map(|start| {
            let end = (start + 1..lines.len())
                .find(|&index| ini_section_of(&lines[index]).is_some())
                .unwrap_or(lines.len());
            (start, end)
        });
    let existing = range.zip(key.as_deref()).and_then(|((start, end), key)| {
        (start + 1..end).find(|&index| {
            ini_key_of(&lines[index]).is_some_and(|(name, _)| name.eq_ignore_ascii_case(key))
        })
    });
    match (key, value, range, existing) {
        (None, _, Some((start, end)), _) => {
            lines.drain(start..end);
        }
        (Some(_), None, _, Some(at)) => {
            lines.remove(at);
        }
        (Some(key), Some(value), _, Some(at)) => lines[at] = format!("{key}={value}"),
        (Some(key), Some(value), Some((_, end)), None) => {
            lines.insert(end, format!("{key}={value}"));
        }
        (Some(key), Some(value), None, None) => {
            lines.push(format!("[{section}]"));
            lines.push(format!("{key}={value}"));
        }
        _ => {}
    }
    let mut text = lines.join(newline);
    if !text.is_empty() {
        text.push_str(newline);
    }
    // A file read one character a byte is written the same way, so the rest of it stays as it was.
    let bytes = if std::str::from_utf8(&bytes).is_ok() {
        Ok(text.into_bytes())
    } else {
        text.chars().map(u8::try_from).collect()
    };
    let Ok(bytes) = bytes else {
        return fail(ERROR_INVALID_PARAMETER, 0);
    };
    match std::fs::write(&resolved, bytes) {
        Ok(()) => 1,
        Err(_) => {
            set_last_error(ERROR_ACCESS_DENIED);
            0
        }
    }
}

pub fn resolve(_dll: &str, name: &str) -> Option<usize> {
    resolve_exports! { name;
        CreateFileW, CreateFileA, CreateFile2, ReadFile, WriteFile, SetFilePointerEx, SetFilePointer,
        GetFileSizeEx, GetFileSize, FlushFileBuffers, SetEndOfFile, GetFileType, GetFileTime,
        SetFileTime,
        GetFileInformationByHandle, GetFileInformationByHandleEx, SetFileInformationByHandle,
        DeleteFileW, DeleteFileA, CreateDirectoryW, CreateDirectoryA, RemoveDirectoryW,
        RemoveDirectoryA,
        MoveFileExW, MoveFileExA, MoveFileW, MoveFileA,
        CopyFileW, CopyFileA, CopyFile2, CreateHardLinkW, CreateSymbolicLinkW,
        SetNamedPipeHandleState, WaitNamedPipeW,
        GetFileAttributesW, GetFileAttributesA, GetFileAttributesExW, GetFileAttributesExA,
        SetFileAttributesW, SetFileAttributesA,
        GetDiskFreeSpaceExW, GetDiskFreeSpaceExA, GetDiskFreeSpaceW, GetLogicalDrives,
        GetFullPathNameW, GetFullPathNameA, GetFinalPathNameByHandleW, GetTempPathW,
        GetCurrentDirectoryW, GetCurrentDirectoryA, SetCurrentDirectoryW, SetCurrentDirectoryA,
        FindFirstFileW, FindFirstFileExW, FindFirstFileA, FindNextFileW, FindNextFileA,
        FindClose,
        CreateIoCompletionPort, PostQueuedCompletionStatus, GetQueuedCompletionStatus,
        GetQueuedCompletionStatusEx,
        GetOverlappedResult, GetOverlappedResultEx, CancelIo, CancelIoEx,
        GetStdHandle, SetStdHandle, AreFileApisANSI, GetConsoleMode, GetConsoleOutputCP,
        WriteConsoleW, ReadConsoleW,
        AddDllDirectory,
        GetPrivateProfileStringW, GetPrivateProfileStringA, GetPrivateProfileIntW,
        WritePrivateProfileStringW, WritePrivateProfileStringA;
        // `api-ms-win-core-file-l1-1-0` exports them; `time` has them.
        "FileTimeToLocalFileTime" => crate::time::FileTimeToLocalFileTime as *const () as usize,
        "LocalFileTimeToFileTime" => crate::time::LocalFileTimeToFileTime as *const () as usize,
        "NtReadFile" => crate::nt::NtReadFile as *const () as usize,
        "NtWriteFile" => crate::nt::NtWriteFile as *const () as usize,
        _ => return None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "jaxe-win32-fs-{tag}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn create(path: &[u16], access: u32, disposition: u32, flags: u32) -> HANDLE {
        unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                0,
                std::ptr::null(),
                disposition,
                flags,
                std::ptr::null_mut(),
            )
        }
    }

    fn dequeue(port: HANDLE, wait: u32) -> Option<(u32, usize, *mut OVERLAPPED)> {
        let (mut bytes, mut key, mut ov) = (0u32, 0usize, std::ptr::null_mut());
        let ok = unsafe { GetQueuedCompletionStatus(port, &mut bytes, &mut key, &mut ov, wait) };
        (ok == 1).then_some((bytes, key, ov))
    }

    /// Reads into `buf`: overlapped at `at`, or else at the file position.
    fn read_at(h: HANDLE, buf: &mut [u8], at: Option<u64>) -> (BOOL, u32) {
        let mut ov = OVERLAPPED::default();
        let ov_ptr = match at {
            Some(at) => {
                ov.Anonymous.Anonymous.Offset = at as u32;
                ov.Anonymous.Anonymous.OffsetHigh = (at >> 32) as u32;
                &raw mut ov
            }
            None => std::ptr::null_mut(),
        };
        let mut n = 0u32;
        // SAFETY: `buf` is writable for its length; `n` and `ov` are live locals.
        let ok =
            unsafe { ReadFile(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n, ov_ptr) };
        (ok, n)
    }

    #[test]
    fn settings_aliases_and_directory_entries_see_the_replaced_shadow_only() {
        let dir = TempDir::new("redirect");
        let root = dir.path().join("real");
        std::fs::create_dir_all(root.join("settings")).unwrap();
        std::os::unix::fs::symlink(&root, dir.path().join("alias")).unwrap();
        let real = root.join("settings/settings.xml");
        let copy = dir.path().join("shadow.xml");
        std::fs::write(&real, b"real").unwrap();
        std::fs::write(&copy, b"overridden").unwrap();
        let shadow = Shadow { original: real.canonicalize().unwrap(), copy: copy.clone() };
        let path = format!("{}/alias/SETTINGS/Settings.XML", dir.path().display());
        let read = || resolve_with(&path, ResolveMode::Existing, Some(&shadow));
        assert_eq!(std::fs::read(read().unwrap()).unwrap(), b"overridden");
        let temp = root.join("settings/temp.xml");
        std::fs::write(&temp, b"replacement").unwrap();
        let dst = resolve_with(&path, ResolveMode::Create, Some(&shadow)).unwrap();
        rename_with_shadow(&temp, &dst, Some(&shadow)).unwrap();
        assert_eq!(std::fs::read(read().unwrap()).unwrap(), b"replacement");
        let found = || find_with(&path, Some(&shadow));
        assert_eq!(found().unwrap().entries[0].meta.len(), 11);
        std::fs::remove_file(copy).unwrap();
        assert_eq!(read(), Err(ERROR_FILE_NOT_FOUND));
        assert!(matches!(found(), Err(ERROR_FILE_NOT_FOUND)));
        assert_eq!(std::fs::read(real).unwrap(), b"real");
    }

    #[test]
    fn layout_matches_windows_x64() {
        assert_eq!(size_of::<FILETIME>(), 8);
        assert_eq!(size_of::<WIN32_FILE_ATTRIBUTE_DATA>(), 36);
        assert_eq!(size_of::<BY_HANDLE_FILE_INFORMATION>(), 52);
        assert_eq!(size_of::<WIN32_FIND_DATAW>(), 592);
        assert_eq!(size_of::<WIN32_FIND_DATAA>(), 320);
        assert_eq!(size_of::<OVERLAPPED>(), 32);
        assert_eq!(size_of::<OVERLAPPED_ENTRY>(), 32);
        assert_eq!(size_of::<CREATEFILE2_EXTENDED_PARAMETERS>(), 32);
        assert_eq!(size_of::<FILE_BASIC_INFO>(), 40);
        assert_eq!(size_of::<FILE_STANDARD_INFO>(), 24);
        assert_eq!(size_of::<FILE_DISPOSITION_INFO>(), 1);
        assert_eq!(size_of::<FILE_END_OF_FILE_INFO>(), 8);
    }

    #[test]
    fn mounts_drives_and_resolves_case_insensitively() {
        let dir = TempDir::new("case");
        std::fs::create_dir_all(dir.path().join("SubDir/Nested")).unwrap();
        std::fs::write(dir.path().join("SubDir/Nested/Data.RPF"), b"hello").unwrap();

        let letter = mount(dir.path()).unwrap();
        assert_eq!(mount(dir.path()), Some(letter));

        let p1 = resolve_path(
            &format!(r"{letter}:\subdir\NESTED\data.rpf"),
            ResolveMode::Existing,
        )
        .unwrap();
        assert_eq!(p1, dir.path().join("SubDir/Nested/Data.RPF"));

        let p2 = resolve_path(
            &format!(r"\\?\{letter}:/../../SUBDIR/./nested/DATA.RPF"),
            ResolveMode::Existing,
        )
        .unwrap();
        assert_eq!(p2, dir.path().join("SubDir/Nested/Data.RPF"));

        let p3 = resolve_path(
            &format!(r"{letter}:\SUBDIR\nested\NewFile.bin"),
            ResolveMode::Create,
        )
        .unwrap();
        assert_eq!(p3, dir.path().join("SubDir/Nested/NewFile.bin"));

        let z_path = resolve_path(
            &format!(
                "Z:{}",
                dir.path()
                    .join("SubDir/Nested/Data.RPF")
                    .to_string_lossy()
                    .replace('/', "\\")
            ),
            ResolveMode::Existing,
        )
        .unwrap();
        assert_eq!(z_path, dir.path().join("SubDir/Nested/Data.RPF"));

        std::fs::write(dir.path().join("SubDir/Nested/Late.bin"), b"late").unwrap();
        let p4 = resolve_path(
            &format!(r"{letter}:\subdir\nested\LATE.BIN"),
            ResolveMode::Existing,
        )
        .unwrap();
        assert_eq!(p4, dir.path().join("SubDir/Nested/Late.bin"));

        unmount(letter);
    }

    #[test]
    fn create_read_write_seek_and_overlapped_pread() {
        let dir = TempDir::new("rw");
        let letter = mount(dir.path()).unwrap();
        let path = w(&format!(r"{letter}:\io.bin"));

        unsafe {
            let h = create(&path, GENERIC_READ, OPEN_EXISTING, 0);
            assert_eq!(h, INVALID_HANDLE_VALUE);
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);

            let both = GENERIC_READ | GENERIC_WRITE;
            let h = create(&path, both, CREATE_NEW, FILE_ATTRIBUTE_NORMAL);
            assert_ne!(h, INVALID_HANDLE_VALUE);
            assert_eq!(last_error(), ERROR_SUCCESS);

            let dup = create(&path, both, CREATE_NEW, 0);
            assert_eq!(dup, INVALID_HANDLE_VALUE);
            assert_eq!(last_error(), ERROR_FILE_EXISTS);

            let data = b"0123456789ABCDEF";
            let mut written = 0u32;
            assert_eq!(
                WriteFile(
                    h,
                    data.as_ptr().cast(),
                    data.len() as u32,
                    &mut written,
                    std::ptr::null_mut()
                ),
                1
            );
            assert_eq!(written, 16);

            let mut size = 0i64;
            assert_eq!(GetFileSizeEx(h, &mut size), 1);
            assert_eq!(size, 16);

            let mut buf = [0u8; 4];
            let mut read = 0u32;
            assert_eq!(read_at(h, &mut buf, Some(6)), (1, 4));
            assert_eq!(&buf, b"6789");

            let mut cur = 0i64;
            assert_eq!(SetFilePointerEx(h, 0, &mut cur, FILE_CURRENT), 1);
            assert_eq!(cur, 16);

            let mut eof_ov = OVERLAPPED::default();
            eof_ov.Anonymous.Anonymous.Offset = 32;
            assert_eq!(
                ReadFile(h, buf.as_mut_ptr().cast(), 4, &mut read, &mut eof_ov),
                0
            );
            assert_eq!(last_error(), ERROR_HANDLE_EOF);
            assert_eq!(GetOverlappedResult(h, &eof_ov, &mut read, 1), 0);
            assert_eq!(last_error(), ERROR_HANDLE_EOF);

            assert_eq!(SetFilePointerEx(h, 10, &mut cur, FILE_BEGIN), 1);
            assert_eq!(SetEndOfFile(h), 1);
            assert_eq!(GetFileSizeEx(h, &mut size), 1);
            assert_eq!(size, 10);

            assert_eq!(FlushFileBuffers(h), 1);
            assert_eq!(GetFileType(h), FILE_TYPE_DISK);
            assert_eq!(crate::sync::CloseHandle(h), 1);

            let h2 = create(&path, GENERIC_READ, OPEN_ALWAYS, 0);
            assert_ne!(h2, INVALID_HANDLE_VALUE);
            assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            assert_eq!(GetFileInformationByHandle(h2, &mut info), 1);
            assert_eq!(info.nFileSizeLow, 10);
            assert_eq!(crate::sync::CloseHandle(h2), 1);
        }
        unmount(letter);
    }

    #[test]
    fn iocp_receives_overlapped_and_posted_completions() {
        let dir = TempDir::new("iocp");
        let letter = mount(dir.path()).unwrap();
        let path = w(&format!(r"{letter}:\async.bin"));
        std::fs::write(dir.path().join("async.bin"), b"abcdefgh").unwrap();

        unsafe {
            let h = create(&path, GENERIC_READ, OPEN_EXISTING, FILE_FLAG_OVERLAPPED);
            assert_ne!(h, INVALID_HANDLE_VALUE);

            let port = CreateIoCompletionPort(h, std::ptr::null_mut(), 0xCAFE, 0);
            assert!(!port.is_null());

            let mut ov = OVERLAPPED::default();
            ov.Anonymous.Anonymous.Offset = 2;
            let mut out = [0u8; 4];
            let mut read = 0u32;
            assert_eq!(
                ReadFile(h, out.as_mut_ptr().cast(), 4, &mut read, &mut ov),
                1
            );
            assert_eq!(&out, b"cdef");

            assert_eq!(dequeue(port, 1000), Some((4, 0xCAFE, &raw mut ov)));

            assert_eq!(dequeue(port, 10), None);
            assert_eq!(last_error(), ERROR_WAIT_TIMEOUT);

            let port_addr = port as usize;
            let consumer = jaxe_linux::sys::tid();
            let producer = std::thread::spawn(move || {
                crate::sync::parked::on_futex(consumer);
                assert_eq!(
                    PostQueuedCompletionStatus(
                        port_addr as HANDLE,
                        77,
                        0xBEEF,
                        std::ptr::null_mut()
                    ),
                    1
                );
            });
            let mut entries = [OVERLAPPED_ENTRY::default(); 4];
            let mut removed = 0u32;
            assert_eq!(
                GetQueuedCompletionStatusEx(port, entries.as_mut_ptr(), 4, &mut removed, 2000, 0),
                1
            );
            producer.join().unwrap();
            assert_eq!(removed, 1);
            assert_eq!(entries[0].lpCompletionKey, 0xBEEF);
            assert_eq!(entries[0].dwNumberOfBytesTransferred, 77);

            assert_eq!(crate::sync::CloseHandle(h), 1);
            assert_eq!(crate::sync::CloseHandle(port), 1);
        }
        unmount(letter);
    }

    #[test]
    fn find_files_wildcards_and_directory_ops() {
        let dir = TempDir::new("find");
        let letter = mount(dir.path()).unwrap();
        let sub = w(&format!(r"{letter}:\Pack"));

        unsafe {
            assert_eq!(CreateDirectoryW(sub.as_ptr(), std::ptr::null()), 1);
            std::fs::write(dir.path().join("Pack/Alpha.rpf"), b"123").unwrap();
            std::fs::write(dir.path().join("Pack/beta.RPF"), b"4567").unwrap();
            std::fs::write(dir.path().join("Pack/readme"), b"ok").unwrap();

            let mut data = WIN32_FIND_DATAW::default();
            let pat = w(&format!(r"{letter}:\pack\*.rpf"));
            let fh = FindFirstFileW(pat.as_ptr(), &mut data);
            assert_ne!(fh, INVALID_HANDLE_VALUE);
            let mut names = Vec::new();
            loop {
                let end = data
                    .cFileName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(MAX_PATH);
                names.push(String::from_utf16_lossy(&data.cFileName[..end]));
                if FindNextFileW(fh, &mut data) == 0 {
                    assert_eq!(last_error(), ERROR_NO_MORE_FILES);
                    break;
                }
            }
            assert_eq!(FindClose(fh), 1);
            assert_eq!(names, ["Alpha.rpf", "beta.RPF"]);

            assert!(wildcard_matches("*.*", "readme"));
            assert!(wildcard_matches("?lpha.*", "Alpha.rpf"));
            assert!(!wildcard_matches("*.txt", "Alpha.rpf"));

            let from = w(&format!(r"{letter}:\pack\alpha.rpf"));
            let to = w(&format!(r"{letter}:\pack\moved.rpf"));
            assert_eq!(
                MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING),
                1
            );
            assert_eq!(GetFileAttributesW(from.as_ptr()), INVALID_FILE_ATTRIBUTES);
            assert_ne!(GetFileAttributesW(to.as_ptr()), INVALID_FILE_ATTRIBUTES);

            let mut ex = WIN32_FILE_ATTRIBUTE_DATA::default();
            assert_eq!(
                GetFileAttributesExW(to.as_ptr(), GetFileExInfoStandard, (&raw mut ex).cast()),
                1
            );
            assert_eq!(ex.nFileSizeLow, 3);

            assert_eq!(DeleteFileW(to.as_ptr()), 1);
            assert_eq!(
                DeleteFileW(w(&format!(r"{letter}:\pack\beta.rpf")).as_ptr()),
                1
            );
            assert_eq!(
                DeleteFileW(w(&format!(r"{letter}:\pack\readme")).as_ptr()),
                1
            );
            assert_eq!(RemoveDirectoryW(sub.as_ptr()), 1);
        }
        unmount(letter);
    }

    #[test]
    fn disk_space_of_a_mounted_drive() {
        let dir = TempDir::new("disk");
        let letter = mount(dir.path()).unwrap();
        let root = w(&format!(r"{letter}:\"));

        unsafe {
            let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
            assert_eq!(
                GetDiskFreeSpaceExW(root.as_ptr(), &mut avail, &mut total, &mut free),
                1
            );
            assert!(total > 0);
            assert!(avail <= total);
        }
        unmount(letter);
    }

    #[test]
    fn unified_handle_table_duplicate_and_delete_on_close() {
        let dir = TempDir::new("dup");
        let letter = mount(dir.path()).unwrap();
        let tmp = w(&format!(r"{letter}:\shared.tmp"));

        unsafe {
            let both = GENERIC_READ | GENERIC_WRITE;
            let h = create(&tmp, both, CREATE_ALWAYS, FILE_FLAG_DELETE_ON_CLOSE);
            assert_ne!(h, INVALID_HANDLE_VALUE);

            let mut written = 0u32;
            assert_eq!(
                WriteFile(
                    h,
                    b"ping".as_ptr().cast(),
                    4,
                    &mut written,
                    std::ptr::null_mut()
                ),
                1
            );

            let mut dup: HANDLE = std::ptr::null_mut();
            let cur_proc = crate::sync::CURRENT_PROCESS_HANDLE;
            assert_eq!(
                crate::sync::DuplicateHandle(cur_proc, h, cur_proc, &mut dup, 0, 0, 2),
                1
            );
            assert_ne!(dup, h);

            assert_eq!(crate::sync::CloseHandle(h), 1);
            assert!(dir.path().join("shared.tmp").is_file());

            let mut buf = [0u8; 4];
            assert_eq!(read_at(dup, &mut buf, Some(0)).0, 1);
            assert_eq!(&buf, b"ping");

            assert_eq!(crate::sync::CloseHandle(dup), 1);
            assert!(!dir.path().join("shared.tmp").exists());
        }
        unmount(letter);
    }

    #[test]
    fn overlapped_hevent_signaling_and_iocp_suppression() {
        let dir = TempDir::new("ov_event");
        let letter = mount(dir.path()).unwrap();
        let path = w(&format!(r"{letter}:\ev.bin"));
        std::fs::write(dir.path().join("ev.bin"), b"ABCDEFGH").unwrap();

        unsafe {
            let both = GENERIC_READ | GENERIC_WRITE;
            let h = create(&path, both, OPEN_EXISTING, FILE_FLAG_OVERLAPPED);
            assert_ne!(h, INVALID_HANDLE_VALUE);

            let port = CreateIoCompletionPort(h, std::ptr::null_mut(), 0x1234, 0);
            assert!(!port.is_null());

            let ev = crate::sync::CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            assert!(!ev.is_null());
            assert_eq!(
                crate::sync::WaitForSingleObject(ev, 0),
                crate::sync::WAIT_TIMEOUT
            );

            let mut ov = OVERLAPPED {
                hEvent: ev,
                ..OVERLAPPED::default()
            };
            let mut buf = [0u8; 4];
            let mut n = 0u32;
            assert_eq!(ReadFile(h, buf.as_mut_ptr().cast(), 4, &mut n, &mut ov), 1);
            assert_eq!(&buf, b"ABCD");
            assert_eq!(
                crate::sync::WaitForSingleObject(ev, 0),
                crate::sync::WAIT_OBJECT_0
            );
            assert_eq!(dequeue(port, 100), Some((4, 0x1234, &raw mut ov)));

            assert_eq!(crate::sync::ResetEvent(ev), 1);
            let mut ov2 = OVERLAPPED {
                hEvent: (ev as usize | 1) as HANDLE,
                ..OVERLAPPED::default()
            };
            ov2.Anonymous.Anonymous.Offset = 4;
            assert_eq!(
                WriteFile(h, b"wxyz".as_ptr().cast(), 4, &mut n, &mut ov2),
                1
            );
            assert_eq!(
                crate::sync::WaitForSingleObject(ev, 0),
                crate::sync::WAIT_OBJECT_0
            );
            assert_eq!(dequeue(port, 10), None);
            assert_eq!(last_error(), ERROR_WAIT_TIMEOUT);

            assert_eq!(crate::sync::CloseHandle(ev), 1);
            assert_eq!(crate::sync::CloseHandle(port), 1);
            assert_eq!(crate::sync::CloseHandle(h), 1);
        }
        unmount(letter);
    }

    #[test]
    fn private_profile_int_reads_values_hex_and_defaults() {
        let dir = TempDir::new("profileint");
        let letter = mount(dir.path()).unwrap();
        std::fs::write(
            dir.path().join("mod.ini"),
            "[s]\ncount = 42\nhex=0x1F\nnegative=-3\nbad=abc\nnoted=1 ; toggle\nempty=\n",
        )
        .unwrap();
        let file = w(&format!(r"{letter}:\mod.ini"));
        let section = w("s");
        let read = |key: &str, default: i32| unsafe {
            let key = w(key);
            GetPrivateProfileIntW(section.as_ptr(), key.as_ptr(), default, file.as_ptr())
        };
        assert_eq!(read("count", 7), 42);
        assert_eq!(read("hex", 7), 31);
        assert_eq!(read("negative", 7), -3i32 as u32);
        assert_eq!(read("bad", 7), 0);
        assert_eq!(read("noted", 7), 1);
        assert_eq!(read("empty", 7), 7);
        assert_eq!(read("missing", 9), 9);
        unmount(letter);
    }

    #[test]
    fn narrow_private_profile_strings_read_and_write_like_the_wide_ones() {
        let dir = TempDir::new("profilenarrow");
        let letter = mount(dir.path()).unwrap();
        let ini = dir.path().join("app.ini");
        std::fs::write(
            &ini,
            "; note\n[App]\nEnabled=true\nShare = 0.50\n[Other]\nx=\"y\"\n",
        )
        .unwrap();
        let c = |s: &str| CString::new(s).unwrap();
        let file = c(&format!(r"{letter}:\app.ini"));
        let wide_file = w(&format!(r"{letter}:\app.ini"));
        let read = |section: Option<&str>, key: Option<&str>, room: usize| {
            let (narrow_section, narrow_key) = (section.map(c), key.map(c));
            let (wide_section, wide_key) = (section.map(w), key.map(w));
            let mut narrow = [0x7Fu8; 64];
            let mut wide = [0x7Fu16; 64];
            // SAFETY: every string is NUL-terminated and outlives the calls; `room` is at most 64.
            let (n, m) = unsafe {
                (
                    GetPrivateProfileStringA(
                        narrow_section
                            .as_ref()
                            .map_or(std::ptr::null(), |s| s.as_ptr()),
                        narrow_key.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                        c"none".as_ptr(),
                        narrow.as_mut_ptr().cast(),
                        room as u32,
                        file.as_ptr(),
                    ) as usize,
                    GetPrivateProfileStringW(
                        wide_section
                            .as_ref()
                            .map_or(std::ptr::null(), |s| s.as_ptr()),
                        wide_key.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                        w("none").as_ptr(),
                        wide.as_mut_ptr(),
                        room as u32,
                        wide_file.as_ptr(),
                    ) as usize,
                )
            };
            assert_eq!(narrow[n], 0, "a NUL ends it");
            assert!(
                narrow[room..].iter().all(|&b| b == 0x7F),
                "nothing past the room given"
            );
            if n + 2 == room {
                assert_eq!(narrow[n + 1], 0, "a cut list ends in two");
            }
            let text = String::from_utf8(narrow[..n].to_vec()).unwrap();
            assert_eq!(
                text,
                String::from_utf16(&wide[..m]).unwrap(),
                "both forms agree"
            );
            text
        };
        assert_eq!(read(Some("app"), Some("ENABLED"), 64), "true");
        assert_eq!(read(Some("App"), Some("Share"), 64), "0.50");
        assert_eq!(read(Some("Other"), Some("x"), 64), "y");
        assert_eq!(read(Some("App"), Some("x"), 64), "none");
        assert_eq!(read(Some("App"), Some("Enabled"), 3), "tr");
        assert_eq!(read(Some("App"), None, 64), "Enabled\0Share\0");
        assert_eq!(read(None, None, 64), "App\0Other\0");
        assert_eq!(read(None, None, 11), "App\0Other\0", "it just fits");
        assert_eq!(read(None, None, 7), "App\0O");
        assert_eq!(read(None, None, 1), "");

        let write = |key: &str, value: Option<&str>| {
            let (key, value) = (c(key), value.map(c));
            // SAFETY: as above.
            unsafe {
                WritePrivateProfileStringA(
                    c"App".as_ptr(),
                    key.as_ptr(),
                    value.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                    file.as_ptr(),
                )
            }
        };
        assert_eq!(write("Enabled", Some("false")), 1);
        assert_eq!(write("New", Some("1")), 1);
        assert_eq!(write("Share", None), 1);
        assert_eq!(
            std::fs::read_to_string(&ini).unwrap(),
            "; note\n[App]\nEnabled=false\nNew=1\n[Other]\nx=\"y\"\n"
        );

        std::fs::write(&ini, b"[App]\r\nName=caf\xE9\r\nShare=2\r\n").unwrap();
        assert_eq!(read(Some("App"), Some("Share"), 64), "2");
        assert_eq!(read(Some("App"), Some("Name"), 64), "caf\u{e9}");
        assert_eq!(write("Share", Some("\u{fc}")), 1);
        let kept = b"[App]\r\nName=caf\xE9\r\nShare=\xFC\r\n";
        assert_eq!(
            std::fs::read(&ini).unwrap(),
            kept,
            "its bytes and line ends stay"
        );
        assert_eq!(write("Share", Some("\u{4e2d}")), 0, "no single byte for it");
        assert_eq!(std::fs::read(&ini).unwrap(), kept);

        std::fs::remove_file(&ini).unwrap();
        assert_eq!(write("Enabled", Some("true")), 1);
        assert_eq!(
            std::fs::read_to_string(&ini).unwrap(),
            "[App]\nEnabled=true\n"
        );
        unmount(letter);
    }

    #[test]
    fn read_file_reads_into_the_card_driver_s_watched_pages() {
        use crate::winmem::tests::{DriverPages, serial};
        const PAGE: usize = jaxe_linux::mem::PAGE;
        let _serial = serial();
        let pages = DriverPages::new();
        let dir = TempDir::new("readwatched");
        let path = dir.path().join("data.bin");
        let data: Vec<u8> = (0..3 * PAGE).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let h = create_file_inner(path.to_str().unwrap(), GENERIC_READ, OPEN_EXISTING, 0);
        assert_ne!(h, INVALID_HANDLE_VALUE);
        let mut read = 0u32;
        let into = (pages.at + PAGE) as *mut c_void;
        // SAFETY: two committed read-write pages of the test.
        let ok = unsafe { ReadFile(h, into, 2 * PAGE as u32, &mut read, std::ptr::null_mut()) };
        assert_eq!((ok, last_error()), (1, ERROR_SUCCESS), "a sequential read");
        assert_eq!(read, 2 * PAGE as u32);
        // SAFETY: as above.
        let landed = unsafe { std::slice::from_raw_parts(into.cast::<u8>(), 2 * PAGE) };
        assert_eq!(landed, &data[..2 * PAGE]);
        assert_eq!(pages.listed(), [PAGE, 2 * PAGE], "the pages read into read as written");

        let mut ov = OVERLAPPED::default();
        ov.Anonymous.Anonymous.Offset = PAGE as u32;
        let into = (pages.at + 3 * PAGE + 100) as *mut c_void;
        // SAFETY: 64 bytes of a committed read-write page of the test.
        let ok = unsafe { ReadFile(h, into, 64, &mut read, &mut ov) };
        assert_eq!((ok, last_error()), (1, ERROR_SUCCESS), "an overlapped read");
        assert_eq!(read, 64);
        assert_eq!(pages.listed(), [PAGE, 2 * PAGE, 3 * PAGE]);
        assert_eq!(crate::sync::CloseHandle(h), 1);
    }

    #[test]
    fn only_a_read_of_an_existing_file_is_offered_to_the_watchers() {
        use crate::file_hooks::tests::Logged;
        let dir = TempDir::new("claims");
        let dir_path = dir.path().to_str().unwrap();
        let file = dir.path().join("data.bin");
        std::fs::write(&file, [1u8; 5]).unwrap();
        let file_path = file.to_str().unwrap();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let taken = || std::mem::take(&mut *log.lock().unwrap());
        // The registry is shared with tests running at once: claim only this test's folder.
        let mut watcher = Logged::new("w", &log, 3);
        watcher.claims.0 = dir_path.into();
        /// Unwatches on drop, so a failed assertion leaves the shared registry clean.
        struct Watching(u64);
        impl Drop for Watching {
            fn drop(&mut self) {
                file_hooks::unwatch(self.0);
            }
        }
        let _watching = Watching(file_hooks::watch(Arc::new(watcher)));

        let opened = format!("w open {file_path} 5");
        let cases: [(&str, u32, u32, u32, &str, &[&str]); 4] = [
            (
                "a read",
                GENERIC_READ,
                OPEN_EXISTING,
                0,
                file_path,
                &[opened.as_str()],
            ),
            (
                "a write",
                GENERIC_READ | GENERIC_WRITE,
                OPEN_EXISTING,
                0,
                file_path,
                &[],
            ),
            (
                "a read that may create",
                GENERIC_READ,
                OPEN_ALWAYS,
                0,
                file_path,
                &[],
            ),
            (
                "a directory",
                GENERIC_READ,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                dir_path,
                &[],
            ),
        ];
        for (case, access, disposition, flags, path, opens) in cases {
            let h = create_file_inner(path, access, disposition, flags);
            assert_ne!(h, INVALID_HANDLE_VALUE, "case {case}");
            assert_eq!(taken(), opens, "case {case}: the watcher is asked");
            assert_eq!(crate::sync::CloseHandle(h), 1);
            let closes: &[&str] = if opens.is_empty() { &[] } else { &["w close 3"] };
            assert_eq!(taken(), closes, "case {case}: closed with its handle");
        }

        let h = create_file_inner(file_path, GENERIC_READ, OPEN_EXISTING, 0);
        taken();
        let (file, claims) = take_std_file_claimed(h).unwrap();
        assert!(get_file(h).is_none(), "the handle is closed");
        assert!(claims.is_some());
        drop(file);
        assert!(taken().is_empty(), "the claim outlives the handle");
        drop(claims);
        assert_eq!(taken(), ["w close 13"], "the second claim's own token");
    }

    /// `ReadFile` on a claimed file. The registry is shared with the tests running at once: each
    /// watcher claims only its own test's file.
    mod readfile {
        use super::*;
        use crate::file_hooks::{FileWatch, Plan};

        type Read<'a> = file_hooks::Read<'a>;
        type PlanFn = fn(&Read<'_>) -> Plan;
        type AfterFn = fn(&Read<'_>, &mut [u8], usize) -> Option<usize>;

        /// A read as a watcher's `after` saw it.
        #[derive(Debug, PartialEq)]
        struct Seen {
            offset: u64,
            source_size: u64,
            destination_size: u64,
            destination: u64,
            filled: usize,
        }

        /// Claims one path and edits its reads by the test's rules.
        struct Edits {
            path: String,
            plan: PlanFn,
            after: AfterFn,
            seen: std::sync::Mutex<Vec<Seen>>,
        }

        impl FileWatch for Edits {
            fn open(&self, path: &str, _len: u64) -> u64 {
                u64::from(path == self.path)
            }

            fn close(&self, _token: u64) {}

            fn before(&self, _token: u64, read: &Read<'_>) -> (Plan, u64) {
                ((self.plan)(read), 0)
            }

            fn after(
                &self,
                _token: u64,
                read: &Read<'_>,
                out: &mut [u8],
                filled: usize,
                _cookie: u64,
            ) -> Option<usize> {
                self.seen.lock().unwrap().push(Seen {
                    offset: read.offset,
                    source_size: read.source_size,
                    destination_size: read.destination_size,
                    destination: read.destination,
                    filled,
                });
                (self.after)(read, out, filled)
            }
        }

        /// A registered watcher, unwatched on drop so a failed assertion leaves the registry
        /// clean.
        struct Watching(Arc<Edits>, u64);

        impl Drop for Watching {
            fn drop(&mut self) {
                file_hooks::unwatch(self.1);
            }
        }

        fn watch(path: &Path, plan: PlanFn, after: AfterFn) -> Watching {
            let edits = Arc::new(Edits {
                path: path.to_str().unwrap().into(),
                plan,
                after,
                seen: Default::default(),
            });
            let handle = file_hooks::watch(edits.clone());
            Watching(edits, handle)
        }

        fn as_usual(_: &Read<'_>) -> Plan {
            Plan::AsUsual
        }

        /// Writes 0xAA over the first byte, if there is one, and serves what was filled.
        fn mark(_: &Read<'_>, out: &mut [u8], filled: usize) -> Option<usize> {
            if let Some(first) = out.first_mut() {
                *first = 0xAA;
            }
            Some(filled)
        }

        /// A 32-byte file holding 0, 1, ..., 31.
        fn data_file(dir: &TempDir, name: &str) -> PathBuf {
            let path = dir.path().join(name);
            std::fs::write(&path, (0..32).collect::<Vec<u8>>()).unwrap();
            path
        }

        fn open(path: &Path) -> HANDLE {
            let h = create_file_inner(path.to_str().unwrap(), GENERIC_READ, OPEN_EXISTING, 0);
            assert_ne!(h, INVALID_HANDLE_VALUE);
            h
        }

        fn position(h: HANDLE) -> i64 {
            let mut at = 0i64;
            // SAFETY: `at` is a live local.
            assert_eq!(unsafe { SetFilePointerEx(h, 0, &mut at, FILE_CURRENT) }, 1);
            at
        }

        #[test]
        fn a_claimed_readfile_is_edited_in_both_paths() {
            fn prefix_4(_: &Read<'_>) -> Plan {
                Plan::Prefix(4)
            }
            const AT_8: [u8; 8] = [8, 9, 10, 11, 12, 13, 14, 15];
            const MARKED_AT_8: [u8; 8] = [0xAA, 9, 10, 11, 12, 13, 14, 15];
            /// (case, plan, an 8-byte streaming read first, 8 bytes read overlapped at Some(at)
            /// or streaming, (count, bytes) of the claimed file, (count, bytes) of its twin)
            type Case = (
                &'static str,
                PlanFn,
                bool,
                Option<u64>,
                (u32, [u8; 8]),
                (u32, [u8; 8]),
            );
            let cases: [Case; 4] = [
                (
                    "overlapped at offset 8",
                    as_usual,
                    false,
                    Some(8),
                    (8, MARKED_AT_8),
                    (8, AT_8),
                ),
                (
                    "streaming after an 8-byte read",
                    as_usual,
                    true,
                    None,
                    (8, MARKED_AT_8),
                    (8, AT_8),
                ),
                (
                    "a prefix of 4 reads 4 and zeroes the rest",
                    prefix_4,
                    false,
                    Some(8),
                    (4, [0xAA, 9, 10, 11, 0, 0, 0, 0]),
                    (8, AT_8),
                ),
                (
                    "a read across the end zeroes what the file lacks",
                    as_usual,
                    false,
                    Some(28),
                    (4, [0xAA, 29, 30, 31, 0, 0, 0, 0]),
                    (4, [28, 29, 30, 31, 0xFF, 0xFF, 0xFF, 0xFF]),
                ),
            ];
            let dir = TempDir::new("readfile-edit");
            for (i, (case, plan, first, at, claimed, twin)) in cases.into_iter().enumerate() {
                let claimed_path = data_file(&dir, &format!("claimed-{i}.bin"));
                let twin_path = data_file(&dir, &format!("twin-{i}.bin"));
                let watching = watch(&claimed_path, plan, mark);
                for (path, (count, bytes)) in [(&claimed_path, claimed), (&twin_path, twin)] {
                    let h = open(path);
                    if first {
                        assert_eq!(read_at(h, &mut [0; 8], None), (1, 8), "case {case}");
                    }
                    let mut buf = [0xFF; 8];
                    assert_eq!(read_at(h, &mut buf, at), (1, count), "case {case}: {path:?}");
                    assert_eq!(buf, bytes, "case {case}: {path:?}");
                    if path == &claimed_path {
                        let seen = watching.0.seen.lock().unwrap().pop();
                        let want = Seen {
                            offset: at.unwrap_or(8),
                            source_size: 8,
                            destination_size: 8,
                            destination: buf.as_ptr() as u64,
                            filled: count as usize,
                        };
                        assert_eq!(seen, Some(want), "case {case}");
                    }
                    assert_eq!(crate::sync::CloseHandle(h), 1);
                }
            }
        }

        #[test]
        fn a_skip_plan_reads_nothing_serves_past_the_end_and_moves_the_position() {
            fn skip_but_at_0(read: &Read<'_>) -> Plan {
                if read.offset == 0 {
                    Plan::AsUsual
                } else {
                    Plan::Skip
                }
            }
            /// At 8 and 32: serves the whole buffer, the first half of it its own; adds nothing
            /// elsewhere.
            fn half_at_8_and_32(read: &Read<'_>, out: &mut [u8], filled: usize) -> Option<usize> {
                if read.offset != 8 && read.offset != 32 {
                    return Some(filled);
                }
                let half = out.len() / 2;
                out[..half].fill(0x5A);
                Some(out.len())
            }
            let dir = TempDir::new("readfile-skip");
            let path = data_file(&dir, "data.bin");
            let watching = watch(&path, skip_but_at_0, half_at_8_and_32);
            let h = open(&path);

            let mut whole = [0xFF; 32];
            assert_eq!(read_at(h, &mut whole, None), (1, 32));
            assert_eq!(whole.to_vec(), (0..32).collect::<Vec<u8>>());

            // Inside the file, a skipped read reads nothing: the watcher's own bytes, then zeros.
            let mut inside = [0xFF; 8];
            assert_eq!(read_at(h, &mut inside, Some(8)), (1, 8));
            assert_eq!(inside, [0x5A, 0x5A, 0x5A, 0x5A, 0, 0, 0, 0]);
            let seen = watching.0.seen.lock().unwrap().pop();
            assert_eq!(seen.map(|s| s.filled), Some(0), "the file is not read");

            let mut tail = [0xFF; 16];
            assert_eq!(read_at(h, &mut tail, None), (1, 16), "served past the end");
            assert_eq!(
                tail,
                [[0x5A; 8], [0; 8]].concat()[..],
                "skipped bytes are zeroed"
            );
            assert_eq!(position(h), 48);

            // Where the watcher adds nothing, the claimed file ends as any file does.
            let mut ov = OVERLAPPED::default();
            ov.Anonymous.Anonymous.Offset = 48;
            let mut n = 0u32;
            // SAFETY: `tail`, `n` and `ov` are live locals.
            unsafe {
                assert_eq!(
                    ReadFile(h, tail.as_mut_ptr().cast(), 16, &mut n, &mut ov),
                    0
                );
                assert_eq!((last_error(), n), (ERROR_HANDLE_EOF, 0));
                assert_eq!(GetOverlappedResult(h, &ov, &mut n, 1), 0);
                assert_eq!(last_error(), ERROR_HANDLE_EOF);
            }
            assert_eq!(crate::sync::CloseHandle(h), 1);
        }

        #[test]
        fn an_iocp_completion_carries_the_served_count() {
            fn serve_4(_: &Read<'_>, _: &mut [u8], _: usize) -> Option<usize> {
                Some(4)
            }
            let dir = TempDir::new("readfile-iocp");
            let path = data_file(&dir, "data.bin");
            let _watching = watch(&path, as_usual, serve_4);
            let h = open(&path);
            // SAFETY: `h` is an open file; every pointer below is a live local.
            unsafe {
                let port = CreateIoCompletionPort(h, std::ptr::null_mut(), 0xF11E, 0);
                assert!(!port.is_null());
                let mut ov = OVERLAPPED::default();
                let mut buf = [0u8; 16];
                let mut n = 0u32;
                assert_eq!(ReadFile(h, buf.as_mut_ptr().cast(), 16, &mut n, &mut ov), 1);
                assert_eq!((n, ov.InternalHigh), (4, 4));
                assert_eq!(dequeue(port, 0), Some((4, 0xF11E, &raw mut ov)));
                assert_eq!(crate::sync::CloseHandle(port), 1);
            }
            assert_eq!(crate::sync::CloseHandle(h), 1);
        }

        #[test]
        fn a_failed_after_fails_the_read() {
            fn fail(_: &Read<'_>, _: &mut [u8], _: usize) -> Option<usize> {
                None
            }
            let dir = TempDir::new("readfile-fail");
            let path = data_file(&dir, "data.bin");
            let _watching = watch(&path, as_usual, fail);
            let h = open(&path);

            assert_eq!(read_at(h, &mut [0; 8], None), (0, 0), "streaming");
            assert_eq!(last_error(), ERROR_READ_FAULT);
            assert_eq!(position(h), 0, "a failed read does not move the position");

            // SAFETY: `h` is an open file; every pointer below is a live local.
            unsafe {
                let port = CreateIoCompletionPort(h, std::ptr::null_mut(), 0xF11E, 0);
                assert!(!port.is_null());
                let ev = crate::sync::CreateEventW(std::ptr::null(), 1, 1, std::ptr::null());
                assert!(!ev.is_null());
                let mut ov = OVERLAPPED {
                    hEvent: ev,
                    ..OVERLAPPED::default()
                };
                let mut buf = [0u8; 8];
                let mut n = 0u32;
                assert_eq!(ReadFile(h, buf.as_mut_ptr().cast(), 8, &mut n, &mut ov), 0);
                assert_eq!((last_error(), n), (ERROR_READ_FAULT, 0), "overlapped");
                assert_eq!(
                    crate::sync::WaitForSingleObject(ev, 0),
                    crate::sync::WAIT_TIMEOUT,
                    "the event is not signalled"
                );
                assert_eq!(dequeue(port, 0), None, "no completion is posted");
                assert_eq!(crate::sync::CloseHandle(ev), 1);
                assert_eq!(crate::sync::CloseHandle(port), 1);
            }
            assert_eq!(crate::sync::CloseHandle(h), 1);
        }
    }
}
