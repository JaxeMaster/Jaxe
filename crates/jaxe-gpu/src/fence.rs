//! Fences: a 64-bit value and the events waiting for it. Nothing runs on a
//! GPU yet, so only signals (the title's, later our queues') move one.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::object::{self, FENCE, HRESULT, Iid, Object, S_OK, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

pub(crate) const FENCE_IIDS: [Iid; 4] = [
    guid(
        0x0a753dcf,
        0xc4d8,
        0x4b91,
        [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
struct Fence {
    object: Object,
    /// Titles also read it straight from memory, at the fence's GPU
    /// address.
    value: AtomicU64,
    flags: u32,
    /// Outstanding requests only. A fence can be signalled backwards.
    waiters: Mutex<Vec<(u64, Completion)>>,
}

enum Completion {
    Event(usize),
    Blocking(Arc<OnceLock<()>>),
    Address(Arc<OnceLock<()>>),
}

fn fence<'a>(this: This) -> &'a Fence {
    // SAFETY: called from fence methods only.
    unsafe { &*this.cast::<Fence>() }
}

pub(crate) extern "system" fn create(
    _: This,
    initial: u64,
    flags: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::debug!(initial, flags, "fence: made");
    let fence = Box::new(Fence {
        object: Object::new(&FUNCTIONS),
        value: AtomicU64::new(initial),
        flags,
        waiters: Mutex::new(Vec::new()),
    });
    object::hand_out(FENCE, fence, iid, &FENCE_IIDS, out)
}

type WakeAddress = unsafe extern "system" fn(*const c_void);
type WaitAddress = unsafe extern "system" fn(*const c_void, *const c_void, usize, u32) -> i32;

struct AddressWait {
    wake: Option<WakeAddress>,
    wait: Option<WaitAddress>,
}

/// The address wait API (`WaitOnAddress` / `WakeByAddressAll`), loaded once.
fn address_wait() -> &'static AddressWait {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };

    static API: OnceLock<AddressWait> = OnceLock::new();
    API.get_or_init(|| {
        let name = windows::core::w!("api-ms-win-core-synch-l1-2-0.dll");
        // SAFETY: NUL-terminated library and procedure names. A loaded
        // API set remains available for the life of the process.
        unsafe {
            let mut module = GetModuleHandleW(name.as_ptr());
            if module.is_null() {
                module = LoadLibraryW(name.as_ptr());
            }
            if module.is_null() {
                return AddressWait {
                    wake: None,
                    wait: None,
                };
            }
            type Procedure = unsafe extern "system" fn() -> isize;
            AddressWait {
                wake: GetProcAddress(module, c"WakeByAddressAll".as_ptr().cast())
                    .map(|proc| std::mem::transmute::<Procedure, WakeAddress>(proc)),
                wait: GetProcAddress(module, c"WaitOnAddress".as_ptr().cast())
                    .map(|proc| std::mem::transmute::<Procedure, WaitAddress>(proc)),
            }
        }
    })
}

/// Wakes the threads waiting on the address for a change of its value.
pub(crate) fn wake_address(addr: *const c_void) {
    if let Some(wake) = address_wait().wake {
        // SAFETY: the live address is a key for waking blocked threads.
        unsafe { wake(addr) };
    }
}

/// Wait for a value change, or the timeout if address waits are unavailable.
///
/// # Safety
///
/// `addr` and `cmp` must be valid, readable, and properly aligned for `size`
/// bytes for the full duration of the call, and `size` must be one of the
/// widths accepted by `WaitOnAddress` (1, 2, 4, or 8 bytes).
pub unsafe fn wait_on_address(
    addr: *const c_void,
    cmp: *const c_void,
    size: usize,
    timeout_ms: u32,
) -> bool {
    if let Some(wait) = address_wait().wait {
        // SAFETY: the caller passes live equally sized values.
        (unsafe { wait(addr, cmp, size, timeout_ms) }) != 0
    } else {
        false
    }
}

fn set_event(event: usize) {
    // SAFETY: the title passed an event handle.
    unsafe { windows_sys::Win32::System::Threading::SetEvent(event as *mut c_void) };
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(
        FENCE,
        iid,
        object::is(iid, &FENCE_IIDS).then_some(this),
        out,
    )
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Fence>(this)
}
/// An owned COM reference to a [`Fence`], keeping it alive while a queue holds
/// a wait or signal (or a deferred late signal) against it even if the title
/// releases its own reference first.
pub(crate) struct FenceRef(usize);

impl FenceRef {
    /// Retains an additional COM reference to `this` (a live [`Fence`]).
    pub(crate) fn retain(this: This) -> Self {
        object::add_ref(this);
        Self(this as usize)
    }

    pub(crate) fn as_this(&self) -> This {
        self.0 as This
    }

    pub(crate) fn addr(&self) -> usize {
        self.0
    }
}

impl Drop for FenceRef {
    fn drop(&mut self) {
        release(self.as_this());
    }
}
/// The title's call: the value.
extern "system" fn completed(this: This) -> u64 {
    let _zone = jaxe_tracy::zone_fine!("fence: completed value");
    fence(this).value.load(Ordering::Acquire)
}
/// The value, for the layer's own looks.
pub(crate) fn value(this: This) -> u64 {
    fence(this).value.load(Ordering::Acquire)
}
impl Fence {
    /// Blocks until `self.value` reaches at least `value` (`SetEventOnCompletion`
    /// with a null event handle). Register under the same lock as [`set`]
    /// before settling, which can both reach the target and rewind the fence.
    fn wait_null_event_with(&self, value: u64, settle: impl FnOnce()) -> HRESULT {
        #[cfg(feature = "bench")]
        let _producer = crate::producer_trace::time(crate::producer_trace::Kind::Fence);
        // Keep the already-complete path lock-free. Check again under the
        // registration lock in case a signal raced the first read.
        if self.value.load(Ordering::Acquire) >= value {
            return S_OK;
        }
        let reached = {
            let mut waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
            if self.value.load(Ordering::Acquire) >= value {
                return S_OK;
            }
            let reached = Arc::new(OnceLock::new());
            waiters.push((value, Completion::Blocking(Arc::clone(&reached))));
            reached
        };
        settle();
        reached.wait();
        S_OK
    }
}

extern "system" fn set_event_on_completion(this: This, value: u64, event: *mut c_void) -> HRESULT {
    let _zone = jaxe_tracy::zone!("fence: SetEventOnCompletion");
    let fence = fence(this);
    if event.is_null() {
        return fence.wait_null_event_with(value, || {
            // With submissions sent to the card and not waited for
            // (`crate::host::late`) the signal may be behind them: settle
            // them without holding `fence.waiters` before blocking.
            if crate::host::late() {
                crate::submitahead::drain(crate::submitahead::Drain::Fence);
                crate::host::settle_for_fence();
            }
        });
    }
    let mut waiters = fence.waiters.lock().unwrap_or_else(|e| e.into_inner());
    if fence.value.load(Ordering::Acquire) >= value {
        set_event(event as usize);
        return S_OK;
    }
    waiters.push((value, Completion::Event(event as usize)));
    #[cfg(feature = "diagnostics")]
    crate::copystat::fence_asked(event as usize);
    S_OK
}
/// The title compares bit 55 of the difference, including at wraparound.
pub fn title_reached(observed: u64, expected: u64) -> bool {
    observed.wrapping_sub(expected) & 0x0080_0000_0000_0000 == 0
}

/// A single slow address wait. A rewind must not erase a signal already
/// delivered to this caller, or make a later wait inherit that completion.
pub struct TitleWait {
    owner: FenceRef,
    reached: Arc<OnceLock<()>>,
}

impl TitleWait {
    pub fn reached(&self) -> bool {
        self.reached.get().is_some()
    }
}

impl Drop for TitleWait {
    fn drop(&mut self) {
        if self.reached() {
            return;
        }
        // A direct memory write or a fallback can end the wait without set.
        let f = fence(self.owner.as_this());
        let mut waiters = f.waiters.lock().unwrap_or_else(|e| e.into_inner());
        waiters.retain(|(_, w)| !matches!(w, Completion::Address(a) if Arc::ptr_eq(a, &self.reached)));
    }
}

/// Register only a Jaxe fence whose address matches the monitored word.
///
/// # Safety
/// The caller holds a live fence interface with a readable function table
/// pointer. A Jaxe table identifies an object created by this module.
pub unsafe fn watch_title_wait(
    obj: *const c_void,
    address: u64,
    expected: u64,
) -> Option<TitleWait> {
    // SAFETY: read only the common table pointer before checking ownership.
    if obj.is_null() || unsafe { obj.cast::<*const *const ()>().read() } != FUNCTIONS.0.as_ptr() {
        return None;
    }
    let this: This = obj.cast();
    if gpu_address(this) != address {
        return None;
    }
    let f = fence(this);
    let mut waiters = f.waiters.lock().unwrap_or_else(|e| e.into_inner());
    let wait = TitleWait {
        owner: FenceRef::retain(this),
        reached: Arc::new(OnceLock::new()),
    };
    let current = f.value.load(Ordering::Acquire);
    if current != u64::MAX && title_reached(current, expected) {
        let _ = wait.reached.set(());
    } else {
        waiters.push((expected, Completion::Address(Arc::clone(&wait.reached))));
    }
    Some(wait)
}

/// Moves the fence to `value` and sets the events that waited for it.
pub(crate) fn set(this: This, value: u64) {
    let fence = fence(this);
    let mut waiters = fence.waiters.lock().unwrap_or_else(|e| e.into_inner());
    fence.value.store(value, Ordering::Release);
    // The threads waiting on the address (the title's fence wait detour) are
    // woken: the value they read changed.
    wake_address((&raw const fence.value) as *const c_void);
    crate::framewaits::reached(this as usize, value);
    waiters.retain(|(wanted, completion)| {
        let ready = match completion {
            Completion::Address(_) => value != u64::MAX && title_reached(value, *wanted),
            _ => *wanted <= value,
        };
        if !ready {
            return true;
        }
        match completion {
            Completion::Event(event) => {
                set_event(*event);
                #[cfg(feature = "diagnostics")]
                crate::copystat::fence_set(*event);
            }
            Completion::Blocking(reached) | Completion::Address(reached) => {
                let _ = reached.set(());
            }
        }
        false
    });
}
pub(crate) extern "system" fn signal(this: This, value: u64) -> HRESULT {
    set(this, value);
    // A queue may have waited for it: what it held runs now.
    crate::queue::release_held(false, crate::queue::Releaser::Fence);
    S_OK
}

extern "system" fn creation_flags(this: This) -> u32 {
    fence(this).flags
}
/// Where the value lives (GPU addresses are CPU addresses).
extern "system" fn gpu_address(this: This) -> u64 {
    (&raw const fence(this).value) as u64
}

/// IUnknown 3, object 4, device child 1, fence 3, fence 1 (2, a console
/// one among them).
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<FENCE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    f[8] = completed as *const (); // 0x40
    f[9] = set_event_on_completion as *const (); // 0x48
    f[10] = signal as *const (); // 0x50
    f[11] = creation_flags as *const (); // 0x58
    f[12] = gpu_address as *const (); // 0x60
    Table(f)
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::time::{Duration, Instant};

    struct TestFence(This);
    // SAFETY: `Fence` synchronizes mutable fields via atomics, Mutex and OnceLock.
    unsafe impl Send for TestFence {}
    unsafe impl Sync for TestFence {}

    impl TestFence {
        fn new(initial: u64) -> Self {
            let mut out: This = std::ptr::null();
            let hr = create(std::ptr::null(), initial, 0, &FENCE_IIDS[0], &mut out);
            assert_eq!(hr, S_OK);
            assert!(!out.is_null());
            Self(out)
        }

        fn ptr(&self) -> This {
            self.0
        }
    }

    impl Drop for TestFence {
        fn drop(&mut self) {
            release(self.0);
        }
    }

    #[test]
    fn address_wait_keeps_a_signal_across_rewind_for_registered_waiters_only() {
        let f = TestFence::new(1);
        let addr = gpu_address(f.ptr());
        // SAFETY: the test owns this live fence throughout.
        let watch = || unsafe { watch_title_wait(f.ptr().cast(), addr, 4).unwrap() };
        let first = watch();
        set(f.ptr(), 3);
        assert!(!first.reached());
        set(f.ptr(), 4);
        set(f.ptr(), 1);
        assert!(first.reached());
        let second = watch();
        assert!(!second.reached());
        drop(second);
        assert!(fence(f.ptr()).waiters.lock().unwrap().is_empty());
        assert!(title_reached(0, (1 << 56) - 1));
    }

    #[test]
    fn deferred_references_survive_the_title_releasing_its_fence() {
        let title = TestFence::new(0);
        let queued = FenceRef::retain(title.ptr());
        drop(title);
        let delayed = FenceRef::retain(queued.as_this());
        drop(queued);
        set(delayed.as_this(), 42);
        assert_eq!(value(delayed.as_this()), 42);
    }

    fn wait_until_true(flag: &AtomicBool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !flag.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn null_event_returns_immediately_when_value_already_reached() {
        let f = TestFence::new(5);
        assert_eq!(
            set_event_on_completion(f.ptr(), 5, std::ptr::null_mut()),
            S_OK
        );
        assert_eq!(
            set_event_on_completion(f.ptr(), 3, std::ptr::null_mut()),
            S_OK
        );
    }

    #[test]
    fn null_event_blocks_until_set_reaches_target_value() {
        let f = Arc::new(TestFence::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let f_w = Arc::clone(&f);
        let done_w = Arc::clone(&done);

        let waiter = std::thread::spawn(move || {
            let hr = set_event_on_completion(f_w.ptr(), 5, std::ptr::null_mut());
            done_w.store(true, Ordering::Release);
            hr
        });

        // Intermediate value below target must not unblock the waiter.
        set(f.ptr(), 3);
        std::thread::sleep(Duration::from_millis(20));
        assert!(!done.load(Ordering::Acquire));

        set(f.ptr(), 5);
        assert!(wait_until_true(&done, Duration::from_secs(2)));
        assert_eq!(waiter.join().unwrap(), S_OK);
    }

    #[test]
    fn null_event_wakes_multiple_waiters_at_their_respective_thresholds() {
        let f = Arc::new(TestFence::new(0));
        let done_3 = Arc::new(AtomicBool::new(false));
        let done_5_a = Arc::new(AtomicBool::new(false));
        let done_5_b = Arc::new(AtomicBool::new(false));

        let spawn_waiter = |target: u64, flag: &Arc<AtomicBool>| {
            let f = Arc::clone(&f);
            let flag = Arc::clone(flag);
            std::thread::spawn(move || {
                let hr = set_event_on_completion(f.ptr(), target, std::ptr::null_mut());
                flag.store(true, Ordering::Release);
                hr
            })
        };

        let w3 = spawn_waiter(3, &done_3);
        let w5a = spawn_waiter(5, &done_5_a);
        let w5b = spawn_waiter(5, &done_5_b);

        set(f.ptr(), 3);
        assert!(wait_until_true(&done_3, Duration::from_secs(2)));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!done_5_a.load(Ordering::Acquire));
        assert!(!done_5_b.load(Ordering::Acquire));

        set(f.ptr(), 5);
        assert!(wait_until_true(&done_5_a, Duration::from_secs(2)));
        assert!(wait_until_true(&done_5_b, Duration::from_secs(2)));
        assert_eq!(w3.join().unwrap(), S_OK);
        assert_eq!(w5a.join().unwrap(), S_OK);
        assert_eq!(w5b.join().unwrap(), S_OK);
    }

    #[test]
    fn null_wait_keeps_a_transient_completion_only_for_existing_waiters() {
        use std::sync::mpsc::channel;

        let f = Arc::new(TestFence::new(1));
        let start = |target| {
            let item = f.clone();
            let (entered, entry) = channel();
            let (proceed, gate) = channel();
            let (finished, result) = channel();
            let worker = std::thread::spawn(move || {
                let hr = fence(item.ptr()).wait_null_event_with(target, || {
                    entered.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(3)).unwrap();
                });
                finished.send(hr).unwrap();
            });
            entry.recv_timeout(Duration::from_secs(3)).unwrap();
            (proceed, result, worker)
        };
        let (resume, first, a) = start(7);
        let (resume_high, higher, b) = start(9);
        set(f.ptr(), 7);
        set(f.ptr(), 3);
        let (resume_new, fresh, c) = start(7);
        for gate in [resume, resume_high, resume_new] {
            gate.send(()).unwrap();
        }

        let early = first.recv_timeout(Duration::from_secs(1)).ok();
        assert_eq!(completed(f.ptr()), 3);
        assert!(fresh.recv_timeout(Duration::from_millis(30)).is_err());
        set(f.ptr(), 7);
        assert_eq!(fresh.recv_timeout(Duration::from_secs(2)).unwrap(), S_OK);
        assert!(higher.recv_timeout(Duration::from_millis(30)).is_err());
        set(f.ptr(), 9);
        assert_eq!(higher.recv_timeout(Duration::from_secs(2)).unwrap(), S_OK);
        for worker in [a, b, c] {
            worker.join().unwrap();
        }
        assert_eq!(early, Some(S_OK), "the first wait needed a second signal");
    }

    #[test]
    fn null_event_does_not_lose_signal_between_initial_check_and_wait() {
        // Settlement runs without the registration lock and can signal
        // before the caller starts waiting on its completion.
        let f = Arc::new(TestFence::new(0));
        let settle_calls = AtomicUsize::new(0);
        let ptr = f.ptr();
        let hr = fence(ptr).wait_null_event_with(7, || {
            settle_calls.fetch_add(1, Ordering::Relaxed);
            set(ptr, 7);
        });
        assert_eq!(hr, S_OK);
        assert_eq!(settle_calls.load(Ordering::Relaxed), 1);

        // Repeated concurrent check-to-wait stress rounds: signaller races
        // directly against the waiter entering `wait_null_event_with`.
        for round in 1..=64u64 {
            let target = 10 + round;
            let f_s = Arc::clone(&f);
            let signaller = std::thread::spawn(move || {
                set(f_s.ptr(), target);
            });
            let hr = fence(f.ptr()).wait_null_event_with(target, || {
                std::thread::yield_now();
            });
            assert_eq!(hr, S_OK);
            signaller.join().unwrap();
        }
    }

    #[test]
    fn non_null_event_registration_and_signal_behavior_unchanged() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

        let f = Arc::new(TestFence::new(1));
        // SAFETY: creating an unnamed manual-reset Win32 event.
        let ev_already = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        let ev_later = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        assert!(!ev_already.is_null() && !ev_later.is_null());

        assert_eq!(set_event_on_completion(f.ptr(), 1, ev_already), S_OK);
        assert_eq!(unsafe { WaitForSingleObject(ev_already, 0) }, WAIT_OBJECT_0);

        assert_eq!(set_event_on_completion(f.ptr(), 4, ev_later), S_OK);
        assert_eq!(unsafe { WaitForSingleObject(ev_later, 0) }, WAIT_TIMEOUT);

        let item = f.clone();
        let waiter = std::thread::spawn(move || {
            set_event_on_completion(item.ptr(), 4, std::ptr::null_mut())
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while fence(f.ptr()).waiters.lock().unwrap().len() != 2 {
            assert!(
                Instant::now() < deadline,
                "blocking request was never registered"
            );
            std::thread::yield_now();
        }
        set(f.ptr(), 4);
        set(f.ptr(), 1);
        assert!(fence(f.ptr()).waiters.lock().unwrap().is_empty());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !waiter.is_finished() {
            assert!(Instant::now() < deadline, "waiter missed the signal");
            std::thread::yield_now();
        }
        assert_eq!(waiter.join().unwrap(), S_OK);
        assert_eq!(completed(f.ptr()), 1);
        assert_eq!(
            unsafe { WaitForSingleObject(ev_later, 1000) },
            WAIT_OBJECT_0
        );

        unsafe {
            CloseHandle(ev_already);
            CloseHandle(ev_later);
        }
    }
}
