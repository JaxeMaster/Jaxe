
use std::fmt;
use std::io;
use std::ops::Range;
use std::ptr::NonNull;

pub mod dirty;
mod host;
mod mapping;
mod own;
mod read;
mod table;

pub use host::{HostRun, host_gap, host_run, kernel_access, next_host_segment, protect_host};
pub use mapping::Mapping;
pub use own::{copy_from, copy_to};
pub(crate) use read::title;
pub use read::{Unmapped, read, read_slots32, read_words, readable, shown, shown_any, shown_runs};
pub use table::{
    Access, Anonymous, Around, Claim, Info, Kind, Owner, PAGE, Pages, Pin, Place, Refused, Released, Reservation, Row,
    SPACE, Source, State, Store, Table, around, claim, close, commit, decommit, hold,
    holds, map, map_unpublished, next_reservation, page_back, page_gone, pin, protect,
    publish, query, ram, release, reservation, reserve, rows, showing, shown_bytes, store,
    transact, unmap, window, with_table_held,
};

pub use crate::sys::page_size;

fn counter(text: &str, name: &str) -> Option<usize> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once(' ')?;
        if key != name {
            return None;
        }
        value.split_whitespace().next()?.parse().ok()
    })
}

pub fn available() -> usize {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut free = counter(&info, "MemAvailable:")
        .unwrap_or_default()
        .saturating_mul(1024);
    if let Ok(group) = std::fs::read_to_string("/proc/self/cgroup")
        && let Some(path) = group.lines().find_map(|line| line.strip_prefix("0::/"))
    {
        let root = std::path::Path::new("/sys/fs/cgroup");
        let here = root.join(path);
        for dir in here.ancestors().take_while(|dir| *dir != root) {
            let bytes = |name| {
                std::fs::read_to_string(dir.join(name))
                    .ok()?
                    .trim()
                    .parse::<usize>()
                    .ok()
            };
            let Some(limit) = ["memory.max", "memory.high"]
                .into_iter()
                .filter_map(bytes)
                .min()
            else {
                continue;
            };
            let Some(used) = bytes("memory.current") else {
                return 0;
            };
            let stat = std::fs::read_to_string(dir.join("memory.stat")).unwrap_or_default();
            let cold = counter(&stat, "inactive_file")
                .unwrap_or_default()
                .saturating_sub(counter(&stat, "file_dirty").unwrap_or_default())
                .saturating_sub(counter(&stat, "file_writeback").unwrap_or_default());
            free = free.min(limit.saturating_sub(used.saturating_sub(cold / 2)));
        }
    }
    free
}

/// One mapping as the kernel lists it in `/proc/self/maps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelMapping {
    pub range: Range<usize>,
    /// `PROT_*` bits.
    pub prot: i32,
    /// Mapped shared, not copy-on-write.
    pub shared: bool,
    /// The inode of the file behind it; 0 for anonymous memory.
    pub inode: u64,
}

impl KernelMapping {
    /// Its access; write or execute alone reads as with read, as on x86 they let reads through.
    pub fn access(&self) -> Access {
        host::access_of(self.prot)
    }
}

/// `struct procmap_query` of `linux/fs.h`.
#[repr(C)]
#[derive(Default)]
struct ProcmapQuery {
    size: u64,
    query_flags: u64,
    query_addr: u64,
    vma_start: u64,
    vma_end: u64,
    vma_flags: u64,
    vma_page_size: u64,
    vma_offset: u64,
    inode: u64,
    dev_major: u32,
    dev_minor: u32,
    vma_name_size: u32,
    build_id_size: u32,
    vma_name_addr: u64,
    build_id_addr: u64,
}
const _: () = assert!(size_of::<ProcmapQuery>() == 104);

/// `PROCMAP_QUERY`: `_IOWR('f', 17, struct procmap_query)`.
const PROCMAP_QUERY: libc::c_ulong = 0xC068_6611;
/// Answers the mapping after the address when none holds it.
const PROCMAP_QUERY_COVERING_OR_NEXT_VMA: u64 = 0x10;
const PROCMAP_VMA_SHARED: u64 = 1 << 3;

/// The mapping holding `at`, else the first one after it, from a kernel that answers for one
/// (6.11 on). `Unsupported` from an older kernel.
fn queried_from(at: usize) -> io::Result<Option<KernelMapping>> {
    use std::os::fd::AsRawFd;
    static MAPS: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    // `File::open` opens it close-on-exec.
    let maps = MAPS
        .get_or_init(|| std::fs::File::open("/proc/self/maps").ok())
        .as_ref()
        .ok_or(io::ErrorKind::Unsupported)?;
    let mut query = ProcmapQuery {
        size: size_of::<ProcmapQuery>() as u64,
        query_flags: PROCMAP_QUERY_COVERING_OR_NEXT_VMA,
        query_addr: at as u64,
        ..Default::default()
    };
    // SAFETY: the call reads and writes `query`, whose size it is told; it asks for no name and
    // no build id, so it writes nowhere else.
    if unsafe { libc::ioctl(maps.as_raw_fd(), PROCMAP_QUERY, &raw mut query) } != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            Some(libc::ENOTTY | libc::EINVAL) => Err(io::ErrorKind::Unsupported.into()),
            _ => Err(error),
        };
    }
    let prot = [libc::PROT_READ, libc::PROT_WRITE, libc::PROT_EXEC]
        .iter()
        .enumerate()
        .filter(|&(bit, _)| query.vma_flags & (1 << bit) != 0)
        .fold(libc::PROT_NONE, |prot, (_, &bit)| prot | bit);
    Ok(Some(KernelMapping {
        range: query.vma_start as usize..query.vma_end as usize,
        prot,
        shared: query.vma_flags & PROCMAP_VMA_SHARED != 0,
        inode: query.inode,
    }))
}

/// One line of `/proc/self/maps`.
fn listed(line: &str) -> Option<KernelMapping> {
    let mut fields = line.split_whitespace();
    let (lo, hi) = fields.next()?.split_once('-')?;
    let perms = fields.next()?.as_bytes();
    let inode = fields.nth(2)?.parse().ok()?;
    let prot = [
        (b'r', libc::PROT_READ),
        (b'w', libc::PROT_WRITE),
        (b'x', libc::PROT_EXEC),
    ]
    .iter()
    .enumerate()
    .filter(|&(i, &(c, _))| perms.get(i) == Some(&c))
    .fold(libc::PROT_NONE, |p, (_, &(_, bit))| p | bit);
    Some(KernelMapping {
        range: usize::from_str_radix(lo, 16).ok()?..usize::from_str_radix(hi, 16).ok()?,
        prot,
        shared: perms.get(3) == Some(&b's'),
        inode,
    })
}

/// As [`queried_from`], read from the whole list.
fn listed_from(at: usize) -> io::Result<Option<KernelMapping>> {
    let maps = std::fs::read_to_string("/proc/self/maps")?;
    Ok(maps
        .lines()
        .filter_map(listed)
        .find(|mapping| mapping.range.end > at))
}

/// The mapping holding `at`, else the first one after it. The list of all mappings is tens of
/// thousands of lines long in a running title, so it is read only where the kernel answers no
/// single one.
fn mapping_from(at: usize) -> Option<KernelMapping> {
    match queried_from(at) {
        Ok(found) => found,
        Err(_) => listed_from(at).ok().flatten(),
    }
}

/// The kernel's mapping holding `at`, whoever made it.
pub fn mapping_at(at: usize) -> Option<KernelMapping> {
    mapping_from(at).filter(|mapping| mapping.range.start <= at)
}

/// The first kernel mapping that starts after `at`.
pub fn next_mapping(at: usize) -> Option<KernelMapping> {
    let mut from = at;
    loop {
        let mapping = mapping_from(from)?;
        if mapping.range.start > at {
            return Some(mapping);
        }
        // It holds `at`, or (another thread mapping or merging meanwhile) starts before it: look
        // past its end. Each answer ends past `from`, so this moves on.
        from = mapping.range.end;
    }
}

fn protections(pages: &Range<usize>) -> io::Result<Vec<(Range<usize>, i32)>> {
    let maps = std::fs::read_to_string("/proc/self/maps")?;
    let mut out = Vec::new();
    let mut at = pages.start;
    for line in maps.lines() {
        let mut fields = line.split_whitespace();
        let (Some(span), Some(perms)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Some((lo, hi)) = span.split_once('-') else {
            continue;
        };
        let (Ok(lo), Ok(hi)) = (usize::from_str_radix(lo, 16), usize::from_str_radix(hi, 16))
        else {
            continue;
        };
        if hi <= at || lo >= pages.end {
            continue;
        }
        if lo > at {
            break;
        }
        let bytes = perms.as_bytes();
        let prot = [
            (b'r', libc::PROT_READ),
            (b'w', libc::PROT_WRITE),
            (b'x', libc::PROT_EXEC),
        ]
        .iter()
        .enumerate()
        .filter(|&(i, &(c, _))| bytes.get(i) == Some(&c))
        .fold(libc::PROT_NONE, |p, (_, &(_, bit))| p | bit);
        let end = hi.min(pages.end);
        out.push((at..end, prot));
        at = end;
        if at == pages.end {
            return Ok(out);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("{at:#x} is not mapped"),
    ))
}

/// The kernel's protection (`PROT_*` bits) of every part of `pages`, whole pages, in order; an
/// error when a page there is not mapped.
pub fn kernel_protections(pages: &Range<usize>) -> io::Result<Vec<(Range<usize>, i32)>> {
    protections(pages)
}

fn set_protection(range: &Range<usize>, prot: i32) -> io::Result<()> {
    // SAFETY: `range` is page-aligned and mapped (from `/proc/self/maps`); changing protection
    // makes no reference invalid.
    if unsafe { libc::mprotect(range.start as *mut libc::c_void, range.len(), prot) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub type Left = Vec<(Range<usize>, i32)>;

pub fn reprotect(parts: &[(Range<usize>, i32)]) -> Result<(), (io::Error, Left)> {
    let mut first = None;
    let mut refused = Vec::new();
    for (range, prot) in parts {
        if let Err(error) = set_protection(range, *prot) {
            first.get_or_insert(error);
            refused.push((range.clone(), *prot));
        }
    }
    first.map_or(Ok(()), |error| Err((error, refused)))
}

#[derive(Debug)]
pub struct PatchError {
    pub source: io::Error,
    pub written: bool,
    pub left: Left,
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.source)?;
        if self.written {
            f.write_str(", after the bytes went in")?;
        }
        for (range, _) in &self.left {
            write!(f, "; {:#x}..{:#x} left writable", range.start, range.end)?;
        }
        Ok(())
    }
}

impl std::error::Error for PatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// # Safety
/// No other reference to those bytes may be in use while `f` runs, other than the code that
/// executes from them; what `f` writes is what the program will find there.
pub unsafe fn patch<R>(at: usize, len: usize, f: impl FnOnce(&mut [u8]) -> R) -> io::Result<R> {
    // SAFETY: as this function's contract.
    unsafe { patch_reporting(at, len, f) }.map_err(|error| error.source)
}

/// # Safety
/// As [`patch`].
pub unsafe fn patch_reporting<R>(
    at: usize,
    len: usize,
    f: impl FnOnce(&mut [u8]) -> R,
) -> Result<R, PatchError> {
    let refused = |source| PatchError {
        source,
        written: false,
        left: Vec::new(),
    };
    if len == 0 {
        // SAFETY: an empty slice at any non-null address.
        return Ok(f(unsafe {
            std::slice::from_raw_parts_mut(std::ptr::NonNull::dangling().as_ptr(), 0)
        }));
    }
    let page = page_size();
    let end = at
        .checked_add(len)
        .ok_or_else(|| refused(io::Error::from(io::ErrorKind::InvalidInput)))?;
    let pages = (at & !(page - 1))..end.div_ceil(page) * page;
    let before = protections(&pages).map_err(refused)?;
    let writable = before
        .iter()
        .map(|(_, p)| p | libc::PROT_READ | libc::PROT_WRITE)
        .fold(0, |a, p| a | p);
    if let Err(source) = set_protection(&pages, writable) {
        let left = reprotect(&before)
            .err()
            .map(|(_, left)| left)
            .unwrap_or_default();
        return Err(PatchError {
            source,
            written: false,
            left,
        });
    }
    // SAFETY: the range is mapped and now readable and writable; the caller owns its bytes.
    let out = f(unsafe { std::slice::from_raw_parts_mut(at as *mut u8, len) });
    reprotect(&before).map_err(|(source, left)| PatchError {
        source,
        written: true,
        left,
    })?;
    Ok(out)
}

pub fn code(bytes: &[u8]) -> io::Result<NonNull<u8>> {
    code_with_data(bytes, 0).map(|(code, _)| code)
}

pub fn code_with_data(bytes: &[u8], data: usize) -> io::Result<(NonNull<u8>, NonNull<u8>)> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    if bytes.is_empty() {
        return Err(invalid());
    }
    let page = page_size();
    let code_len = bytes.len().next_multiple_of(page);
    let total = code_len
        .checked_add(data.next_multiple_of(page))
        .ok_or_else(invalid)?;
    let mut mapping = Mapping::anonymous(total, Access::ReadWrite)?;
    mapping.as_mut_slice().ok_or_else(invalid)?[..bytes.len()].copy_from_slice(bytes);
    mapping.protect(0..code_len, Access::ReadExecute)?;
    // The code lives for the process: never unmapped.
    let code = std::mem::ManuallyDrop::new(mapping).addr();
    Ok((
        NonNull::new(code as *mut u8).ok_or_else(invalid)?,
        NonNull::new((code + code_len) as *mut u8).ok_or_else(invalid)?,
    ))
}

const REACH: usize = 1 << 31;

const NEAR_ALIGN: usize = 64 << 10;

pub fn near(range: Range<usize>, len: usize) -> io::Result<NonNull<u8>> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let len = len
        .checked_next_multiple_of(PAGE)
        .filter(|&len| len > 0 && range.start <= range.end)
        .ok_or_else(invalid)?;
    let lowest = range.end.saturating_sub(REACH).max(NEAR_ALIGN);
    let highest = range.start.checked_add(REACH).ok_or_else(invalid)?;
    let refused = |refused: Refused| io::Error::from_raw_os_error(refused.errno());
    let base = reserve(
        Place::Within { lowest, highest },
        len,
        NEAR_ALIGN,
        Owner::Ours,
    )
    .map_err(refused)?;
    if let Err(error) = commit(base, len, Access::ReadWrite) {
        let _ = release(base);
        return Err(refused(error));
    }
    NonNull::new(base as *mut u8).ok_or_else(invalid)
}

/// Closes `len` bytes of a [`near`] mapping from `at` (whole pages) as code: read and execute from
/// here on, and written again only through [`patch`].
pub fn seal(at: NonNull<u8>, len: usize) -> io::Result<()> {
    protect(at.as_ptr() as usize, len, Access::ReadExecute)
        .map(|_| ())
        .map_err(|refused| io::Error::from_raw_os_error(refused.errno()))
}

/// Gives a [`near`] mapping back, for one whose code was never built or that nothing jumps to any
/// more. Nothing may refer to it.
pub fn unmap_near(at: NonNull<u8>) {
    let _ = release(at.as_ptr() as usize);
}

#[cfg(test)]
#[path = "../../../tests/write_probe.rs"]
mod write_probe;

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pages: usize, access: Access) -> Mapping {
        Mapping::anonymous(pages * page_size(), access).unwrap()
    }

    #[test]
    fn a_read_only_span_across_two_protections_is_written_and_both_come_back() {
        let page = page_size();
        let mapping = map(2, Access::Read);
        let at = mapping.addr();
        set_protection(
            &(at + page..at + 2 * page),
            libc::PROT_READ | libc::PROT_EXEC,
        )
        .unwrap();
        // SAFETY: the mapping is ours and nothing else reads it.
        let n = unsafe {
            patch(at + page - 2, 4, |b| {
                b.copy_from_slice(&[1, 2, 3, 4]);
                b.len()
            })
        }
        .unwrap();
        assert_eq!(n, 4);
        let mut back = [0; 4];
        assert!(crate::fault::read(at + page - 2, &mut back));
        assert_eq!(back, [1, 2, 3, 4]);
        let prots = protections(&(at..at + 2 * page)).unwrap();
        assert_eq!(
            prots,
            vec![
                (at..at + page, libc::PROT_READ),
                (at + page..at + 2 * page, libc::PROT_READ | libc::PROT_EXEC)
            ]
        );
    }

    fn never_writable(at: usize) {
        use std::os::fd::AsRawFd;
        let exe = std::fs::File::open("/proc/self/exe").unwrap();
        // SAFETY: over a page of ours that nothing else refers to.
        let got = unsafe {
            libc::mmap(
                at as *mut libc::c_void,
                page_size(),
                libc::PROT_READ,
                libc::MAP_SHARED | libc::MAP_FIXED,
                exe.as_raw_fd(),
                0,
            )
        };
        assert_eq!(got as usize, at);
    }

    #[test]
    fn a_range_whose_second_mapping_refuses_to_open_leaves_the_first_as_it_was() {
        let page = page_size();
        let mapping = map(2, Access::ReadExecute);
        let at = mapping.addr();
        never_writable(at + page);
        let mut called = false;
        // SAFETY: the mapping is ours; `patch` must refuse before `f` runs.
        let r = unsafe { patch_reporting(at + page - 2, 4, |_| called = true) };
        let error = r.unwrap_err();
        assert_eq!(error.source.raw_os_error(), Some(libc::EACCES));
        assert!(!called);
        assert!(!error.written, "nothing went in");
        assert_eq!(error.left, vec![], "nothing left writable");
        assert_eq!(
            protections(&(at..at + 2 * page)).unwrap(),
            vec![
                (at..at + page, libc::PROT_READ | libc::PROT_EXEC),
                (at + page..at + 2 * page, libc::PROT_READ)
            ]
        );
    }

    #[test]
    fn a_protection_that_cannot_be_put_back_leaves_no_other_part_writable() {
        let page = page_size();
        let mapping = map(3, Access::Read);
        let at = mapping.addr();
        set_protection(
            &(at + page..at + 2 * page),
            libc::PROT_READ | libc::PROT_WRITE,
        )
        .unwrap();
        // SAFETY: the mapping is ours and nothing else reads it.
        let r = unsafe {
            patch_reporting(at + page - 1, page + 2, |b| {
                b.fill(7);
                // While the bytes are in, the middle page becomes one that is never writable: its
                // read and write cannot be put back.
                never_writable(at + page);
            })
        };
        let error = r.unwrap_err();
        assert_eq!(error.source.raw_os_error(), Some(libc::EACCES));
        assert!(error.written, "the bytes went in");
        let middle = (at + page..at + 2 * page, libc::PROT_READ | libc::PROT_WRITE);
        assert_eq!(error.left, vec![middle.clone()]);
        let left = format!("{:#x}..{:#x}", at + page, at + 2 * page);
        assert!(error.to_string().contains(&left), "{error}");
        let (again, refused) = reprotect(&error.left).unwrap_err();
        assert_eq!(
            (again.raw_os_error(), refused),
            (Some(libc::EACCES), vec![middle])
        );
        for part in [at..at + page, at + 2 * page..at + 3 * page] {
            assert_eq!(
                protections(&part).unwrap(),
                vec![(part.clone(), libc::PROT_READ)],
                "{part:x?}"
            );
        }
    }

    #[test]
    fn an_unmapped_address_is_refused_and_nothing_is_called() {
        // The first pages are below `vm.mmap_min_addr`: never mapped, whatever other tests map.
        let at = page_size();
        let mut called = false;
        // SAFETY: the range is not mapped; `patch` must refuse before touching it.
        let r = unsafe { patch(at, 8, |_| called = true) };
        assert!(r.is_err());
        assert!(!called);
    }

    #[test]
    fn code_is_read_and_execute_and_never_writable_and_its_data_page_is_zeroed_read_write() {
        let page = page_size();
        let (code, data) = code_with_data(&[0xc3, 0x90], 10).unwrap();
        let (code, data) = (code.as_ptr() as usize, data.as_ptr() as usize);
        assert_eq!(data, code + page, "the data follows the code's page");
        assert_eq!(
            protections(&(code..data + page)).unwrap(),
            vec![
                (code..data, libc::PROT_READ | libc::PROT_EXEC),
                (data..data + page, libc::PROT_READ | libc::PROT_WRITE)
            ]
        );
        // SAFETY: both pages are ours: the code's bytes were written before it was sealed, the data
        // page is writable.
        unsafe {
            assert_eq!(
                std::slice::from_raw_parts(code as *const u8, 3),
                [0xc3, 0x90, 0]
            );
            assert_eq!(std::slice::from_raw_parts(data as *const u8, 10), [0; 10]);
            (data as *mut u8).write(7);
            assert_eq!((data as *const u8).read(), 7);
        }
    }

    #[test]
    fn code_without_data_is_sealed_pages_and_empty_code_is_refused() {
        let page = page_size();
        let one = super::code(&[0xc3; 3]).unwrap().as_ptr() as usize;
        assert_eq!(
            protections(&(one..one + page)).unwrap(),
            vec![(one..one + page, libc::PROT_READ | libc::PROT_EXEC)]
        );
        let two = super::code(&vec![0x90; page + 1]).unwrap().as_ptr() as usize;
        assert_eq!(
            protections(&(two..two + 2 * page)).unwrap(),
            vec![(two..two + 2 * page, libc::PROT_READ | libc::PROT_EXEC)]
        );
        assert_eq!(
            super::code(&[]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    #[test]
    fn near_is_within_reach_of_the_whole_range_writable_first_and_sealed_never_both() {
        let page = page_size();
        let image = map(16, Access::Read);
        let range = image.addr()..image.addr() + 16 * page;
        let got = near(range.clone(), 2 * page + 1).unwrap();
        let at = got.as_ptr() as usize;
        let end = at + 3 * page;
        assert_eq!(at % NEAR_ALIGN, 0);
        assert!(i32::try_from(at as i64 - range.end as i64).is_ok());
        assert!(i32::try_from(end as i64 - 1 - range.start as i64).is_ok());
        assert!(
            end <= range.start || at >= range.end,
            "not over the range itself"
        );
        assert_eq!(
            protections(&(at..end)).unwrap(),
            vec![(at..end, libc::PROT_READ | libc::PROT_WRITE)]
        );
        let row = query(at).expect("a row of the table");
        assert_eq!(row.reservation.range, at..end);
        assert_eq!(row.reservation.owner, Owner::Ours);
        // SAFETY: the mapping is ours, zeroed and writable.
        unsafe {
            assert_eq!(
                std::slice::from_raw_parts(at as *const u8, 3 * page),
                vec![0; 3 * page]
            );
            got.as_ptr().write(0xc3);
        }
        seal(got, 2 * page).unwrap();
        assert_eq!(
            protections(&(at..end)).unwrap(),
            vec![
                (at..at + 2 * page, libc::PROT_READ | libc::PROT_EXEC),
                (at + 2 * page..end, libc::PROT_READ | libc::PROT_WRITE)
            ]
        );
        // SAFETY: sealed code of ours, a lone `ret`.
        unsafe { std::mem::transmute::<*mut u8, extern "C" fn()>(got.as_ptr())() };
        let other = near(range.clone(), 1).unwrap();
        assert_ne!(other, got);
        unmap_near(other);
        assert!(query(other.as_ptr() as usize).is_none(), "given back");
        assert_eq!(
            near(range, 0).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    /// A range far above where the kernel places mappings, nothing mapped there.
    fn quiet(len: usize) -> usize {
        static SLOT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE;
        loop {
            let slot = SLOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            assert!(slot < 64, "no quiet range");
            let at = (1usize << 45) + slot * (1 << 36);
            // SAFETY: FIXED_NOREPLACE never maps over anything.
            let got = unsafe { libc::mmap(at as *mut libc::c_void, len, libc::PROT_NONE, flags, -1, 0) };
            if got as usize == at {
                return at;
            }
        }
    }

    #[test]
    fn the_kernel_s_answer_and_the_list_agree_on_mappings_and_holes() {
        let page = page_size();
        let at = quiet(4 * page);
        let rw = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: pages of our own mapping, which nothing refers into.
        unsafe {
            assert_eq!(libc::mprotect(at as *mut libc::c_void, page, rw), 0);
            assert_eq!(libc::munmap((at + page) as *mut libc::c_void, page), 0);
        }
        // SAFETY: a name and a flag.
        let fd = unsafe { libc::memfd_create(c"maps".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(fd >= 0);
        // SAFETY: our own descriptor and a stat buffer.
        let inode = unsafe {
            assert_eq!(libc::ftruncate(fd, page as i64), 0);
            let mut stat: libc::stat = std::mem::zeroed();
            assert_eq!(libc::fstat(fd, &mut stat), 0);
            stat.st_ino
        };
        // SAFETY: MAP_FIXED over the last page of our own mapping.
        let got = unsafe {
            libc::mmap(
                (at + 3 * page) as *mut libc::c_void,
                page,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_SHARED | libc::MAP_FIXED,
                fd,
                0,
            )
        };
        assert_eq!(got as usize, at + 3 * page);
        // SAFETY: the mapping holds the file.
        unsafe { libc::close(fd) };
        let first = KernelMapping {
            range: at..at + page,
            prot: rw,
            shared: false,
            inode: 0,
        };
        let none = KernelMapping {
            range: at + 2 * page..at + 3 * page,
            prot: libc::PROT_NONE,
            shared: false,
            inode: 0,
        };
        let file = KernelMapping {
            range: at + 3 * page..at + 4 * page,
            prot: libc::PROT_READ | libc::PROT_EXEC,
            shared: true,
            inode,
        };
        let cases = [
            (at + 5, &first),
            (at + page, &none),
            (at + 2 * page + 9, &none),
            (at + 4 * page - 1, &file),
        ];
        for (addr, want) in cases {
            let kernel = queried_from(addr).expect("PROCMAP_QUERY, Linux 6.11 on");
            assert_eq!(kernel.as_ref(), Some(want), "{addr:#x}");
            assert_eq!(listed_from(addr).unwrap().as_ref(), Some(want), "{addr:#x}");
        }
        assert_eq!(mapping_at(at + page), None);
        assert_eq!(mapping_at(at + page - 1), Some(first.clone()));
        assert_eq!(next_mapping(at), Some(none.clone()));
        assert_eq!(next_mapping(at + page), Some(none));
        assert_eq!(next_mapping(at + 2 * page), Some(file.clone()));
        assert_eq!(file.access(), Access::ReadExecute);
        assert_eq!(first.access(), Access::ReadWrite);
        // SAFETY: our own pages.
        unsafe { libc::munmap(at as *mut libc::c_void, 4 * page) };
    }

    #[test]
    fn a_list_line_reads_its_range_access_sharing_and_inode() {
        let cases = [
            (
                "7f00-7f10 rw-p 00000000 00:00 0 ",
                Some((0x7f00..0x7f10, libc::PROT_READ | libc::PROT_WRITE, false, 0)),
            ),
            (
                "1000-3000 r-xs 00001000 fd:01 4242   /usr/lib/x.so",
                Some((0x1000..0x3000, libc::PROT_READ | libc::PROT_EXEC, true, 4242)),
            ),
            (
                "a000-b000 ---p 00000000 00:00 0      [anon:guard]",
                Some((0xa000..0xb000, libc::PROT_NONE, false, 0)),
            ),
            ("not a line", None),
        ];
        for (line, want) in cases {
            let got = listed(line).map(|m| (m.range, m.prot, m.shared, m.inode));
            assert_eq!(got, want, "{line}");
        }
    }

    #[test]
    fn near_refuses_a_range_nothing_reaches() {
        let error = near((1 << 32)..(6 << 32), 1).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ENOMEM));
    }
}
