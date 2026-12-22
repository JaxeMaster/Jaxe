use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

thread_local! {
    static WORKER: Cell<bool> = const { Cell::new(false) };
}

pub fn enable_worker_handoffs() {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    WORKER.set(*SUPPORTED.get_or_init(|| {
        use std::arch::x86_64::__cpuid;
        __cpuid(0x8000_0000).eax >= 0x8000_0001 && __cpuid(0x8000_0001).ecx & (1 << 29) != 0
    }));
}

pub(super) fn enabled() -> bool {
    WORKER.get()
}

pub(super) fn changed(word: &AtomicU32, seen: u32) -> bool {
    unsafe {
        std::arch::asm!("monitorx", in("rax") word.as_ptr(), in("ecx") 0, in("edx") 0, options(nostack));
    }
    if word.load(Ordering::Acquire) != seen {
        return true;
    }
    unsafe {
        std::arch::asm!(
            "xchg rbx, rdx",
            "mwaitx",
            "xchg rbx, rdx",
            inout("rdx") 36_864u64 => _,
            in("eax") 0,
            in("ecx") 2,
            options(nostack),
        );
    }
    word.load(Ordering::Acquire) != seen
}

pub(super) struct Registered<'a>(&'a AtomicU32);

impl<'a> Registered<'a> {
    pub(super) fn new(count: &'a AtomicU32) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
