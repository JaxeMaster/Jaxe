//! Parallel CPU staging of large mandatory transfers. Independent one-helper
//! limits avoid queuing a relay readback behind an upload (or vice versa).
//! Join before the original unmap, sparse fallback or fence publication.
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

pub(super) const MIN_BYTES: usize = 4 << 20;
static UPLOAD: AtomicBool = AtomicBool::new(false);
static READBACK: AtomicBool = AtomicBool::new(false);

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::automatic(&ON, "JAXE_TRANSFER_LANES")
}

struct Lease<'a>(&'a AtomicBool);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn split(
    lane: &AtomicBool,
    name: &str,
    first: impl FnOnce() -> bool,
    second: impl FnOnce() -> bool + Send,
) -> Option<bool> {
    lane.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .ok()?;
    let _lease = Lease(lane);
    std::thread::scope(|s| {
        let handle = std::thread::Builder::new()
            .name(name.into())
            .spawn_scoped(s, second)
            .ok()?;
        let left = first();
        Some(handle.join().expect("transfer worker") && left)
    })
}

pub(super) fn upload(src: usize, dst: usize, len: usize) -> bool {
    if len >= MIN_BYTES
        && enabled()
        && dst.abs_diff(src) >= len
        && src.checked_add(len).is_some()
        && dst.checked_add(len).is_some()
    {
        let cut = (len / 2) & !0xffff;
        if let Some(ok) = split(
            &UPLOAD,
            "jaxe-upload",
            || super::read_to(src as _, dst as _, cut, true),
            // The helper has no caller TLS or ownership context. Always
            // ask the kernel, including for previously readable mappings.
            || super::read_via_kernel((src + cut) as _, (dst + cut) as _, len - cut),
        ) {
            if ok {
                return true;
            }
        }
    }
    super::read_to(src as _, dst as _, len, true)
}

// SAFETY: caller has mapped the complete padded source and validated every
// destination row. Neither allocation is released until this function returns.
pub(super) unsafe fn readback(dst: usize, src: usize, row: usize, rows: usize, pitch: usize) {
    let copy = |range: std::ops::Range<usize>| {
        for line in range {
            // SAFETY: see caller contract. Parallel writes require pitch >= row.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    (src as *const u8).add(line * row.next_multiple_of(256)),
                    (dst as *mut u8).add(line * pitch),
                    row,
                )
            };
        }
        true
    };
    if rows > 1 && pitch >= row && row.saturating_mul(rows) >= MIN_BYTES && enabled() {
        let mid = rows / 2;
        if split(
            &READBACK,
            "jaxe-readback",
            || copy(0..mid),
            || copy(mid..rows),
        )
        .is_some()
        {
            return;
        }
    }
    copy(0..rows);
}

#[test]
fn independent_lanes_drain_and_busy_lanes_fall_back() {
    let busy = AtomicBool::new(true);
    assert_eq!(
        split(&busy, "busy", || unreachable!(), || unreachable!()),
        None
    );
    let spare = AtomicBool::new(false);
    assert_eq!(split(&spare, "test", || false, || true), Some(false));
    assert!(!spare.load(Ordering::Acquire));
}

#[test]
fn large_upload_and_odd_readback_preserve_padding() {
    let (row, rows, pitch) = (4093usize, 1027, 4101);
    let src: Vec<_> = (0..4096 * rows).map(|i| (i % 251) as u8).collect();
    let mut staged = vec![0u8; src.len()];
    let mut landed = vec![255u8; rows * pitch];
    assert!(upload(
        src.as_ptr() as _,
        staged.as_mut_ptr() as _,
        src.len()
    ));
    assert_eq!(src, staged);
    // SAFETY: owned, disjoint slices span the last row including padding.
    unsafe {
        readback(
            landed.as_mut_ptr() as _,
            staged.as_ptr() as _,
            row,
            rows,
            pitch,
        )
    };
    for (a, b) in staged.chunks(4096).zip(landed.chunks(pitch)) {
        assert_eq!(&a[..row], &b[..row]);
        assert!(b[row..].iter().all(|&x| x == 255));
    }
}
