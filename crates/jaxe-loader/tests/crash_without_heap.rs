//! The first line of a crash is said even when the heap no longer works.
#![cfg(windows)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD,
};

static BROKEN: AtomicBool = AtomicBool::new(false);

/// The system's heap until it is broken: then every use ends the process.
struct Heap;

// SAFETY: forwards to the system's allocator, or does not return.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if BROKEN.load(Relaxed) {
            std::process::abort();
        }
        // SAFETY: forwarded.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: forwarded.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static HEAP: Heap = Heap;

#[test]
fn a_crash_with_a_broken_heap_still_says_where() {
    const CHILD: &str = "JAXE_TEST_CRASH_HEAP_CHILD";
    if std::env::var_os(CHILD).is_some() {
        // SAFETY: plain data, for which zeroes are valid.
        let (mut record, mut context): (EXCEPTION_RECORD, CONTEXT) =
            unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        record.ExceptionCode = 0xc000_0005_u32 as i32;
        record.ExceptionAddress = 0x1234_5678 as _;
        record.NumberParameters = 2;
        record.ExceptionInformation[1] = 0x2dc2;
        let info = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: &mut context,
        };
        BROKEN.store(true, Relaxed);
        // SAFETY: the pointers are to a record and a context that live on.
        unsafe { jaxe_loader::report_unhandled(&info) };
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "--nocapture",
            "a_crash_with_a_broken_heap_still_says_where",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the heap was not broken");
    assert!(
        said.contains("ending on 0xc0000005 at address 0x12345678, data 0x2dc2, jaxe.exe at 0x"),
        "{said}"
    );
}
