#![allow(non_snake_case)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use jaxe_probe::{Mutex, MutexGuard};

use jaxe_linux::clock::Deadline;
use jaxe_linux::futex::{self, Woke};

use crate::sync::HANDLE;
use crate::winerror::{ERROR_GEN_FAILURE, ERROR_INVALID_HANDLE};
use crate::{guard, locked, require};

pub type PAPCFUNC = Option<unsafe extern "win64" fn(usize)>;
/// Called with the caller's context, the status block's address and 0.
pub type IoApcRoutine = Option<unsafe extern "win64" fn(usize, usize, usize)>;

enum Apc {
    User(PAPCFUNC, usize),
    Io {
        routine: IoApcRoutine,
        context: usize,
        status: usize,
    },
    Timer(crate::sync::TimerApc),
}

pub(crate) struct ApcQueue {
    pub(crate) seq: AtomicU32,
    queue: Mutex<VecDeque<Apc>>,
}

/// An alertable wait's alert: ready while APCs are queued, never taken by the wait (they run
/// after it ends), its word `seq`.
impl jaxe_linux::wait::Waitable for ApcQueue {
    fn word(&self) -> &AtomicU32 {
        &self.seq
    }

    fn take(&self) -> jaxe_linux::wait::Taken {
        if self.is_pending() { jaxe_linux::wait::Taken::Yes } else { jaxe_linux::wait::Taken::No }
    }

    fn ready(&self) -> bool {
        self.is_pending()
    }
}

impl ApcQueue {
    pub(crate) const fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            queue: Mutex::new(VecDeque::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Apc>> {
        locked(&self.queue)
    }

    pub(crate) fn is_pending(&self) -> bool {
        !self.lock().is_empty()
    }

    fn push(&self, apc: Apc) {
        self.lock().push_back(apc);
        self.seq.fetch_add(1, Ordering::SeqCst);
        // Only the owning thread sleeps on `seq`.
        futex::wake(&self.seq, 1);
    }

    pub(crate) fn deliver(&self) -> bool {
        let mut ran = false;
        loop {
            let next = self.lock().pop_front();
            let Some(apc) = next else {
                return ran;
            };
            ran |= match apc {
                Apc::User(Some(func), data) => {
                    // SAFETY: the caller of `QueueUserAPC` promised a callable
                    // `PAPCFUNC`; it runs on the thread it was queued to, inside
                    // that thread's alertable wait, as on Windows.
                    unsafe { func(data) };
                    true
                }
                Apc::Io {
                    routine: Some(routine),
                    context,
                    status,
                } => {
                    // SAFETY: as above, promised by the caller of the file call.
                    unsafe { routine(context, status, 0) };
                    true
                }
                Apc::User(None, _) | Apc::Io { routine: None, .. } => true,
                Apc::Timer(timer) => timer.run(),
            };
        }
    }
}

/// Sleeps until `until` or an APC queued to this thread; whether one ran.
pub(crate) fn alertable_sleep(until: Deadline) -> bool {
    let me = crate::thread::current_thread_object();
    let apc = &me.apc;
    loop {
        let seq = apc.seq.load(Ordering::SeqCst);
        if apc.deliver() {
            return true;
        }
        if futex::wait(&apc.seq, seq, until) == Woke::TimedOut {
            return apc.deliver();
        }
    }
}

pub(crate) fn deliver_current() -> bool {
    crate::thread::current_thread_object().apc.deliver()
}

pub extern "win64" fn QueueUserAPC(pfnAPC: PAPCFUNC, hThread: HANDLE, dwData: usize) -> u32 {
    guard(0, || {
        let thread = crate::thread::resolve_thread_obj(hThread).ok_or(ERROR_INVALID_HANDLE)?;
        require(!thread.exited(), ERROR_GEN_FAILURE)?;
        queue(&thread, Apc::User(pfnAPC, dwData));
        Ok(1)
    })
}

/// A thread that ends while this queues runs nothing more.
fn queue(thread: &crate::thread::ThreadObj, apc: Apc) {
    thread.apc.push(apc);
    if thread.exited() {
        thread.apc.lock().clear();
    }
}

/// Queues a file call's completion routine to the calling thread.
pub(crate) fn queue_io(routine: IoApcRoutine, context: usize, status: usize) {
    queue(
        &crate::thread::current_thread_object(),
        Apc::Io {
            routine,
            context,
            status,
        },
    );
}

pub(crate) fn queue_timer(thread: &crate::thread::ThreadObj, timer: crate::sync::TimerApc) {
    queue(thread, Apc::Timer(timer));
}

/// Takes what `timer` queued out of `thread`'s queue.
pub(crate) fn remove_timer(
    thread: &crate::thread::ThreadObj,
    timer: *const crate::sync::WaitableTimer,
) {
    let others = |apc: &Apc| !matches!(apc, Apc::Timer(queued) if queued.is_of(timer));
    thread.apc.lock().retain(others);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::mpsc;
    use std::sync::Arc;
    use jaxe_probe::Mutex;
    use std::time::{Duration, Instant};

    use crate::sync::parked;
    use crate::sync::{
        CloseHandle, CreateEventW, DuplicateHandle, FALSE, SetEvent, TRUE,
        WAIT_IO_COMPLETION, WAIT_OBJECT_0, WAIT_TIMEOUT, WaitForMultipleObjectsEx,
        WaitForSingleObject, WaitForSingleObjectEx,
    };
    use crate::thread::{
        CreateThread, GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, last_error,
    };
    use crate::time::{
        FILETIME, GetSystemTimeAsFileTime, INFINITE, NtDelayExecution, STATUS_SUCCESS,
        STATUS_USER_APC, SleepEx,
    };

    type Log = Arc<Mutex<Vec<(u32, usize)>>>;

    struct Record {
        log: Log,
        tag: usize,
    }

    unsafe extern "win64" fn record_apc(data: usize) {
        // SAFETY: `data` is the `Box<Record>` leaked by `queue`.
        let rec = unsafe { Box::from_raw(data as *mut Record) };
        rec.log
            .lock()
            .unwrap()
            .push((GetCurrentThreadId(), rec.tag));
    }

    fn queue(h: HANDLE, log: &Log, tag: usize) -> u32 {
        let rec = Box::into_raw(Box::new(Record {
            log: Arc::clone(log),
            tag,
        }));
        let ok = QueueUserAPC(Some(record_apc), h, rec as usize);
        if ok == 0 {
            // SAFETY: refused, so `record_apc` never takes it.
            drop(unsafe { Box::from_raw(rec) });
        }
        ok
    }

    fn new_log() -> Log {
        Arc::new(Mutex::new(Vec::new()))
    }

    fn manual_event() -> HANDLE {
        let ev = unsafe { CreateEventW(ptr::null(), TRUE, FALSE, ptr::null()) };
        assert!(!ev.is_null());
        ev
    }

    pub(crate) fn own_thread_handle() -> HANDLE {
        let mut handle: HANDLE = ptr::null_mut();
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                GetCurrentThread(),
                GetCurrentProcess(),
                &mut handle,
                0,
                FALSE,
                0,
            )
        };
        assert_eq!(ok, TRUE);
        handle
    }

    #[test]
    fn an_apc_ends_each_alertable_wait_on_the_thread_it_was_queued_to() {
        let log = new_log();
        let unset = manual_event();
        let set = manual_event();
        assert_eq!(SetEvent(set), TRUE);
        let events = [unset as usize, set as usize];
        let (tx, rx) = mpsc::channel();
        let (entering_tx, entering_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            tx.send((own_thread_handle() as usize, GetCurrentThreadId()))
                .unwrap();
            let handles = events.map(|event| event as HANDLE);
            let mut now = FILETIME::default();
            unsafe { GetSystemTimeAsFileTime(&mut now) };
            let relative: i64 = -200_000_000;
            let absolute = now.to_ticks() as i64 + 400_000_000;
            let waits: [&dyn Fn() -> bool; 5] = [
                &|| WaitForSingleObjectEx(handles[0], INFINITE, TRUE) == WAIT_IO_COMPLETION,
                &|| {
                    let all = unsafe {
                        WaitForMultipleObjectsEx(2, handles.as_ptr(), TRUE, INFINITE, TRUE)
                    };
                    all == WAIT_IO_COMPLETION
                },
                &|| SleepEx(INFINITE, TRUE) == WAIT_IO_COMPLETION,
                &|| unsafe { NtDelayExecution(1, &relative) } == STATUS_USER_APC,
                &|| unsafe { NtDelayExecution(1, &absolute) } == STATUS_USER_APC,
            ];
            for wait in waits {
                entering_tx.send(()).unwrap();
                let _ = done_tx.send(wait());
            }
        });
        let (h, worker_tid) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let h = h as HANDLE;
        for n in 0..5 {
            entering_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            parked::on_futex(worker_tid);
            assert_eq!(queue(h, &log, n), 1);
            let ended = done_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("the APC did not end wait {n}"));
            assert!(ended, "wait {n} ended without the APC");
        }
        let ran: Vec<(u32, usize)> = (0..5).map(|n| (worker_tid, n)).collect();
        assert_eq!(*log.lock().unwrap(), ran);
        for handle in [h, unset, set] {
            assert_eq!(CloseHandle(handle), TRUE);
        }
    }

    #[test]
    fn non_alertable_wait_keeps_apcs_queued_until_an_alertable_one_runs_them_in_order() {
        let log = new_log();
        let ev = manual_event();
        let evu = ev as usize;
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker_log = Arc::clone(&log);
        std::thread::spawn(move || {
            tx.send((own_thread_handle() as usize, GetCurrentThreadId()))
                .unwrap();
            let waited = WaitForSingleObjectEx(evu as HANDLE, 10_000, FALSE);
            let ran_during_wait = worker_log.lock().unwrap().len();
            let first = SleepEx(0, TRUE);
            let second = SleepEx(0, TRUE);
            let _ = done_tx.send((waited, ran_during_wait, first, second));
        });
        let (h, worker_tid) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let h = h as HANDLE;
        parked::on_futex(worker_tid);
        for tag in 1..=3 {
            assert_eq!(queue(h, &log, tag), 1);
        }
        assert_eq!(SetEvent(ev), TRUE);

        let (waited, ran_during_wait, first, second) =
            done_rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(waited, WAIT_OBJECT_0);
        assert_eq!(ran_during_wait, 0);
        assert_eq!(first, WAIT_IO_COMPLETION);
        assert_eq!(
            second, 0,
            "the first SleepEx(0, TRUE) runs every queued APC"
        );
        assert_eq!(
            *log.lock().unwrap(),
            vec![(worker_tid, 1), (worker_tid, 2), (worker_tid, 3)]
        );
        assert_eq!(CloseHandle(h), TRUE);
        assert_eq!(CloseHandle(ev), TRUE);
    }

    #[test]
    fn signaled_object_wins_over_a_pending_apc_and_apcs_queued_at_entry_run_without_waiting() {
        let log = new_log();
        let me = GetCurrentThreadId();
        let signaled = manual_event();
        assert_eq!(SetEvent(signaled), TRUE);
        let unsignaled = manual_event();

        assert_eq!(WaitForSingleObjectEx(unsignaled, 20, TRUE), WAIT_TIMEOUT);
        let start = Instant::now();
        assert_eq!(SleepEx(20, TRUE), 0);
        assert!(start.elapsed() >= Duration::from_millis(20));
        assert_eq!(SleepEx(0, TRUE), 0);
        let start = Instant::now();
        let mut now = FILETIME::default();
        unsafe { GetSystemTimeAsFileTime(&mut now) };
        let absolute = now.to_ticks() as i64 + 200_000;
        assert_eq!(unsafe { NtDelayExecution(1, &absolute) }, STATUS_SUCCESS);
        assert!(start.elapsed() >= Duration::from_millis(15));

        assert_eq!(queue(GetCurrentThread(), &log, 1), 1);
        let handles = [unsignaled, signaled];
        assert_eq!(
            unsafe { WaitForMultipleObjectsEx(2, handles.as_ptr(), FALSE, INFINITE, TRUE) },
            WAIT_OBJECT_0 + 1
        );
        assert!(log.lock().unwrap().is_empty());

        assert_eq!(
            WaitForSingleObjectEx(unsignaled, 10_000, TRUE),
            WAIT_IO_COMPLETION
        );
        assert_eq!(queue(GetCurrentThread(), &log, 2), 1);
        assert_eq!(SleepEx(10_000, TRUE), WAIT_IO_COMPLETION);
        assert_eq!(queue(GetCurrentThread(), &log, 3), 1);
        let zero: i64 = 0;
        assert_eq!(unsafe { NtDelayExecution(0, &zero) }, STATUS_SUCCESS);
        assert_eq!(unsafe { NtDelayExecution(1, &zero) }, STATUS_USER_APC);
        assert_eq!(*log.lock().unwrap(), vec![(me, 1), (me, 2), (me, 3)]);

        assert_eq!(CloseHandle(signaled), TRUE);
        assert_eq!(CloseHandle(unsignaled), TRUE);
    }

    unsafe extern "win64" fn non_alertable_worker(param: *mut c_void) -> u32 {
        let ev = param as HANDLE;
        WaitForSingleObject(ev, 10_000)
    }

    #[test]
    fn exited_thread_drops_its_apcs_and_refuses_new_ones() {
        let log = new_log();
        let ev = manual_event();
        let th = unsafe {
            CreateThread(
                ptr::null(),
                0,
                Some(non_alertable_worker),
                ev,
                0,
                ptr::null_mut(),
            )
        };
        assert!(!th.is_null());
        assert_eq!(queue(th, &log, 1), 1);
        assert_eq!(SetEvent(ev), TRUE);
        assert_eq!(WaitForSingleObject(th, 15_000), WAIT_OBJECT_0);
        assert!(
            log.lock().unwrap().is_empty(),
            "an exiting thread ran an APC"
        );

        assert_eq!(queue(th, &log, 2), 0);
        assert_eq!(last_error(), ERROR_GEN_FAILURE);
        assert!(log.lock().unwrap().is_empty());
        assert_eq!(CloseHandle(th), TRUE);
        assert_eq!(CloseHandle(ev), TRUE);
    }
}
