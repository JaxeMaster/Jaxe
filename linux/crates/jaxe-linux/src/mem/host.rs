//! The host's own images: this executable and its shared objects. The table does not hold them,
//! as the dynamic loader mapped them.

use std::ffi::{c_int, c_void};
use std::ops::Range;

use super::{Access, PAGE, Refused};

/// Pages of one image with one access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRun {
    pub image: Range<usize>,
    /// From the page asked about to the end of the run.
    pub run: Range<usize>,
    pub access: Access,
}

/// The page-aligned segments of one image, in address order.
type Segments = Vec<Range<usize>>;

unsafe extern "C" fn each_image(
    info: *mut libc::dl_phdr_info,
    _: usize,
    visit: *mut c_void,
) -> c_int {
    // SAFETY: `dl_iterate_phdr`'s arguments; `visit` is what `images` passed.
    let (info, visit) = unsafe { (&*info, &mut *visit.cast::<&mut dyn FnMut(Segments)>()) };
    if info.dlpi_phdr.is_null() {
        return 0;
    }
    // SAFETY: the object's program headers.
    let headers = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()) };
    let segments: Segments = headers
        .iter()
        .filter(|h| h.p_type == libc::PT_LOAD && h.p_memsz > 0)
        .map(|h| {
            let start = (info.dlpi_addr + h.p_vaddr) as usize;
            start - start % PAGE..(start + h.p_memsz as usize).next_multiple_of(PAGE)
        })
        .collect();
    if !segments.is_empty() {
        visit(segments);
    }
    0
}

fn images(mut visit: impl FnMut(Segments)) {
    let mut visit: &mut dyn FnMut(Segments) = &mut visit;
    // SAFETY: `each_image` gets back the pointer to `visit`, which outlives the call.
    unsafe { libc::dl_iterate_phdr(Some(each_image), (&raw mut visit).cast()) };
}

/// The image with a segment at `at`, and that segment.
fn image_at(at: usize) -> Option<(Range<usize>, Range<usize>)> {
    let mut found = None;
    images(|segments| {
        if let Some(segment) = segments.iter().find(|s| s.contains(&at)) {
            let image = segments[0].start..segments[segments.len() - 1].end;
            found = Some((image, segment.clone()));
        }
    });
    found
}

/// The end and access of the run of pages at `page`, up to `end`.
fn run_at(page: usize, end: usize) -> Option<(usize, Access)> {
    let mapping = super::mapping_at(page)?;
    Some((mapping.range.end.min(end), access_of(mapping.prot)))
}

pub(super) fn access_of(prot: c_int) -> Access {
    let has = |bit| prot & bit != 0;
    match (
        has(libc::PROT_READ),
        has(libc::PROT_WRITE),
        has(libc::PROT_EXEC),
    ) {
        (false, false, false) => Access::None,
        (_, false, false) => Access::Read,
        (_, true, false) => Access::ReadWrite,
        (_, false, true) => Access::ReadExecute,
        (_, true, true) => Access::ReadWriteExecute,
    }
}

/// The run of a host image's pages that `at` is in. It asks the kernel, as a segment's access is
/// not what its header says once it is relocated.
pub fn host_run(at: usize) -> Option<HostRun> {
    let (image, segment) = image_at(at)?;
    let page = at - at % PAGE;
    let (end, access) = run_at(page, segment.end)?;
    Some(HostRun {
        image,
        run: page..end,
        access,
    })
}

/// The access the kernel gives the page at `at`, for memory the table does not hold: the host's
/// images and what the host or a mod mapped itself. `None` where nothing is mapped.
pub fn kernel_access(at: usize) -> Option<Access> {
    super::mapping_at(at - at % PAGE).map(|mapping| access_of(mapping.prot))
}

/// The start of the first segment of a host image after `at`. Some images have holes between
/// theirs.
pub fn next_host_segment(at: usize) -> Option<usize> {
    let mut next = None;
    images(|segments| {
        let starts = segments.iter().map(|segment| segment.start);
        next = starts.filter(|&start| start > at).chain(next).min();
    });
    next
}

/// From the end of the last host image segment at or before `at` to the start of the first one
/// after it: the span around `at` no segment is in, when none holds `at`.
pub fn host_gap(at: usize) -> Range<usize> {
    let (mut start, mut end) = (0, usize::MAX);
    images(|segments| {
        for segment in segments {
            if segment.end <= at {
                start = start.max(segment.end);
            } else if segment.start > at {
                end = end.min(segment.start);
            }
        }
    });
    start..end
}

/// Changes the access of pages of one segment of a host image, and answers the first page's
/// before.
pub fn protect_host(at: usize, len: usize, access: Access) -> Result<Access, Refused> {
    let end = at
        .checked_add(len)
        .and_then(|end| end.checked_next_multiple_of(PAGE))
        .filter(|_| len > 0)
        .ok_or(Refused::Asked)?;
    let range = at - at % PAGE..end;
    let (_, segment) = image_at(at).ok_or(Refused::NotReserved)?;
    if range.end > segment.end {
        return Err(Refused::NotReserved);
    }
    let (_, before) = run_at(range.start, range.end).ok_or(Refused::NotCommitted)?;
    super::set_protection(&range, access.bits())
        .map_err(|e| Refused::Kernel(e.raw_os_error().unwrap_or(libc::EINVAL)))?;
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Relocated at start, so it is in pages the loader makes read-only afterwards.
    static TABLE: [fn(); 1] = [|| {}];

    #[test]
    fn a_host_image_answers_for_its_code_and_data() {
        let code = host_run(host_run as *const () as usize + 1).expect("our own code");
        assert_eq!(code.access, Access::ReadExecute);
        let at = host_run as *const () as usize + 1;
        assert!(
            code.run.contains(&at) && code.run.start == at - at % PAGE,
            "{code:x?}"
        );
        assert!(code.image.start <= code.run.start && code.run.end <= code.image.end);

        let libc = host_run(libc::getpid as *const () as usize).expect("the C library's code");
        assert_eq!(libc.access, Access::ReadExecute);
        assert_ne!(libc.image, code.image);
        assert!(next_host_segment(0).is_some_and(|first| first <= code.image.start));
        let mut own = Vec::new();
        images(|segments| {
            if segments[0].start == code.image.start {
                own = segments;
            }
        });
        assert!(own.len() > 1);
        for pair in own.windows(2) {
            assert_eq!(next_host_segment(pair[0].start), Some(pair[1].start));
        }

        let parts = super::super::protections(&code.run).unwrap();
        assert_eq!(
            parts[0],
            (code.run.clone(), code.access.bits()),
            "as the whole list has it"
        );

        let heap = Box::new(0u8);
        assert_eq!(host_run(&raw const *heap as usize), None);
        assert_eq!(host_run(0), None);
    }

    #[test]
    fn the_kernel_answers_the_access_of_any_mapping_and_none_where_nothing_is() {
        let code = crate::mem::code(&[0xC3]).unwrap().as_ptr() as usize;
        let heap = Box::new(0u8);
        let cases = [
            ("our own code", host_run as *const () as usize, Some(Access::ReadExecute)),
            ("a page mapped outside the table", code + 1, Some(Access::ReadExecute)),
            ("the heap", &raw const *heap as usize, Some(Access::ReadWrite)),
            ("nothing", 0x1000, None),
        ];
        for (name, at, want) in cases {
            assert_eq!(kernel_access(at), want, "{name}");
        }
    }

    #[test]
    fn a_host_table_takes_a_write_once_it_is_made_writable() {
        let at = std::hint::black_box(&TABLE).as_ptr() as usize;
        assert_eq!(host_run(at).unwrap().access, Access::Read);
        assert_eq!(protect_host(at, 8, Access::ReadWrite), Ok(Access::Read));
        assert_eq!(host_run(at).unwrap().access, Access::ReadWrite);
        // SAFETY: writable now; the same value goes back.
        unsafe {
            let word = at as *mut usize;
            word.write_volatile(word.read_volatile());
        }
        assert_eq!(protect_host(at, 8, Access::Read), Ok(Access::ReadWrite));
        assert_eq!(host_run(at).unwrap().access, Access::Read);

        assert_eq!(protect_host(at, 0, Access::Read), Err(Refused::Asked));
        assert_eq!(
            protect_host(at, 1 << 40, Access::Read),
            Err(Refused::NotReserved)
        );
        assert_eq!(protect_host(0, 8, Access::Read), Err(Refused::NotReserved));
    }
}
