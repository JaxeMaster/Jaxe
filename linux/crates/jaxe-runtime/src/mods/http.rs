//! The `http` table (ABI v1.6): HTTPS GETs for a mod whose `mod.toml` says `network = true`,
//! made outside the title's network by [`super::host_net`]'s helper with curl.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;

use jaxe_linux::host_fetch::{self, Answer, Get};
use jaxe_linux::host_sockets::HostSockets;
use jaxe_mod::net::{HTTP_MOST_BODY, HTTP_MOST_TIMEOUT_MS, HTTP_MOST_WAITING, HttpAnswer, HttpDoneFn, HttpGet};

use super::callbacks::Callback;

const _: () = assert!(HTTP_MOST_BODY == host_fetch::MOST_BODY && HTTP_MOST_TIMEOUT_MS == host_fetch::MOST_TIMEOUT_MS);

/// Handles of every mod's GETs, so one mod's handle never names another's.
static NEXT: AtomicI64 = AtomicI64::new(1);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    /// `done` runs on this thread.
    Calling(ThreadId),
    Over,
}

/// One GET the helper is making.
struct Live {
    /// The title's end: shutting it cancels the GET.
    socket: OwnedFd,
    phase: Mutex<Phase>,
    changed: Condvar,
}

#[derive(Default)]
struct Gets {
    /// Every GET whose `done` may still run: it leaves once `done` returned or never will.
    live: HashMap<i64, Arc<Live>>,
    /// The mod is closing: no new GET.
    closed: bool,
}

type Table = Arc<Mutex<Gets>>;

/// A mod's GETs, cancelled when it closes.
pub(super) struct Requests {
    /// Its `mod.toml` says `network = true`.
    allowed: bool,
    live: Table,
}

impl Requests {
    pub(super) fn new(allowed: bool) -> Self {
        Self { allowed, live: Table::default() }
    }

    fn gets(&self) -> std::sync::MutexGuard<'_, Gets> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts `get`, answered to `done` on a thread of its own: its handle, or `-errno`.
    fn start(&self, helper: Option<&HostSockets>, get: Result<Get, i32>, done: Callback<HttpDoneFn>) -> i64 {
        if !self.allowed {
            return -i64::from(libc::EACCES);
        }
        let get = match get {
            Ok(get) => get,
            Err(errno) => return -i64::from(errno),
        };
        let Some(helper) = helper else {
            return -i64::from(libc::ENOSYS);
        };
        let mut gets = self.gets();
        if gets.closed {
            return -i64::from(libc::ECANCELED);
        }
        if gets.live.len() >= HTTP_MOST_WAITING as usize {
            return -i64::from(libc::EAGAIN);
        }
        let socket = match helper.get(&get) {
            Ok(socket) => socket,
            Err(e) => return -i64::from(e.raw_os_error().unwrap_or(libc::EIO)),
        };
        let handle = NEXT.fetch_add(1, Ordering::Relaxed);
        let request = Arc::new(Live { socket, phase: Mutex::new(Phase::Waiting), changed: Condvar::new() });
        gets.live.insert(handle, request.clone());
        let table = self.live.clone();
        let spawned = jaxe_linux::thread::spawn(jaxe_linux::thread::Class::Background, "jaxe mod http", 0, move || {
            answer(&request, handle, &done);
            // Only now: until `done` has returned, a cancel from any thread must find it to wait.
            table.lock().unwrap_or_else(|e| e.into_inner()).live.remove(&handle);
        });
        if let Err(e) = spawned {
            gets.live.remove(&handle);
            return -i64::from(e.raw_os_error().unwrap_or(libc::EAGAIN));
        }
        handle
    }

    /// Cancels `handle`: once this returns its `done` is not called, and is not running unless on
    /// this very thread.
    fn cancel(&self, handle: i64) {
        let mut gets = self.gets();
        let Some(request) = gets.live.get(&handle).cloned() else {
            return;
        };
        let mut phase = request.phase.lock().unwrap_or_else(|e| e.into_inner());
        match *phase {
            Phase::Waiting => {
                *phase = Phase::Over;
                // `done` will never run: the slot frees at once.
                gets.live.remove(&handle);
                // SAFETY: a plain call on a socket `request` owns.
                unsafe { libc::shutdown(request.socket.as_raw_fd(), libc::SHUT_RDWR) };
            }
            Phase::Calling(on) if on != std::thread::current().id() => {
                drop(gets);
                drop(request.changed.wait_while(phase, |p| matches!(p, Phase::Calling(_))));
            }
            Phase::Calling(_) | Phase::Over => {}
        }
    }

    /// Refuses new GETs, then cancels every one the mod still has.
    pub(super) fn close(&self) {
        let handles: Vec<i64> = {
            let mut gets = self.gets();
            gets.closed = true;
            gets.live.keys().copied().collect()
        };
        for handle in handles {
            self.cancel(handle);
        }
    }
}

/// Waits for `request`'s answer and gives it to `done`, unless it was cancelled first.
fn answer(request: &Live, handle: i64, done: &Callback<HttpDoneFn>) {
    let made = host_fetch::receive_answer(request.socket.as_raw_fd());
    {
        let mut phase = request.phase.lock().unwrap_or_else(|e| e.into_inner());
        if *phase != Phase::Waiting {
            return;
        }
        *phase = Phase::Calling(std::thread::current().id());
    }
    // The helper went away without answering.
    let made = made.unwrap_or(Answer { error: libc::EIO, status: 0, flags: 0, body: Vec::new() });
    let lent = HttpAnswer {
        error: -made.error,
        status: made.status,
        flags: made.flags,
        reserved: 0,
        body: made.body.as_ptr(),
        len: made.body.len() as u64,
    };
    // SAFETY: the mod gave `done` for this; `lent` and its body live for the call.
    done.dispatch(|done, user| unsafe { done(user, handle, &lent) });
    *request.phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Over;
    request.changed.notify_all();
}

/// The GET `request` asks for, or the errno refusing it, and its `done`.
///
/// # Safety
/// `request` is null or a readable `HttpGet` whose strings are readable for the call.
unsafe fn read_request(request: *const HttpGet) -> Result<(Get, HttpDoneFn, usize), i32> {
    if request.is_null() || !request.is_aligned() {
        return Err(libc::EINVAL);
    }
    // SAFETY: checked non-null and aligned; the mod lends at least `size`.
    let size = unsafe { (&raw const (*request).size).read() };
    if (size as usize) < size_of::<HttpGet>() {
        return Err(libc::EINVAL);
    }
    // SAFETY: as above, and `size` covers the whole struct.
    let r = unsafe { request.read() };
    let (Some(done), 0) = (r.done, r.reserved) else {
        return Err(libc::EINVAL);
    };
    // SAFETY: the mod lends its strings for the call.
    let (url, headers) = unsafe { (r.url.text(host_fetch::MOST_URL), r.headers.text(host_fetch::MOST_HEADERS)) };
    let (Some(url), Some(headers)) = (url, headers) else {
        return Err(libc::EINVAL);
    };
    let get = Get::new(url, headers, r.timeout_ms, r.connect_timeout_ms, r.body_cap).ok_or(libc::EINVAL)?;
    Ok((get, done, r.user))
}

pub(super) unsafe extern "C" fn get_ffi(ctx: usize, request: *const HttpGet) -> i64 {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    let Some(c) = (unsafe { super::mod_ctx(ctx) }) else {
        return -i64::from(libc::EINVAL);
    };
    // SAFETY: the mod lends `request` for the call.
    let (get, done) = match unsafe { read_request(request) } {
        Ok((get, done, user)) => (Ok(get), c.calls.bind(done, user)),
        Err(errno) => (Err(errno), c.calls.bind(refused as HttpDoneFn, 0)),
    };
    c.http.start(super::host_net::helper(), get, done)
}

/// Never called: stands in for a refused request's `done`.
unsafe extern "C" fn refused(_: usize, _: i64, _: *const HttpAnswer) {}

pub(super) unsafe extern "C" fn cancel_ffi(ctx: usize, handle: i64) {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    if let Some(c) = unsafe { super::mod_ctx(ctx) } {
        c.http.cancel(handle);
    }
}

#[cfg(test)]
mod tests {
    use super::super::callbacks::Callbacks;
    use super::*;
    use std::sync::mpsc;

    struct Heard(mpsc::Sender<(i64, i32, u32, u32, Vec<u8>)>);

    unsafe extern "C" fn heard(user: usize, handle: i64, answer: *const HttpAnswer) {
        // SAFETY: the test passes a live `Heard` and the host lends a live answer.
        let (heard, a) = unsafe { (&*(user as *const Heard), &*answer) };
        let body = unsafe { std::slice::from_raw_parts(a.body, a.len as usize) }.to_vec();
        let _ = heard.0.send((handle, a.error, a.status, a.flags, body));
    }

    /// A helper serving over a pair with `answers` given to its GETs in turn (none: it never
    /// answers), and the title's end.
    fn fake_helper(answers: Vec<Option<Answer>>) -> (HostSockets, std::thread::JoinHandle<()>) {
        let [ours, theirs] = jaxe_linux::programs::socket_pair().unwrap();
        let serving = std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut message = vec![0u8; host_fetch::MOST_REQUEST + 1];
            for answer in answers {
                let (got, mut fds) = jaxe_linux::programs::receive(theirs.as_raw_fd(), &mut message, 1).unwrap();
                if got == 0 {
                    return;
                }
                assert!(Get::decode(&message[..got]).is_some());
                jaxe_linux::programs::send(theirs.as_raw_fd(), &0i32.to_le_bytes(), None).unwrap();
                let socket = fds.pop().unwrap();
                match answer {
                    Some(answer) => host_fetch::send_answer(socket.as_raw_fd(), &answer).unwrap(),
                    None => kept.push(socket),
                }
            }
            let mut rest = [0u8; 1];
            let _ = jaxe_linux::programs::receive(theirs.as_raw_fd(), &mut rest, 0);
        });
        (HostSockets::over(ours), serving)
    }

    fn get() -> Get {
        Get::new("https://example.org/latest", "Accept: x\r\n", 4000, 0, 64).unwrap()
    }

    #[test]
    fn only_a_mod_that_asked_and_a_well_formed_request_and_a_helper_start_a_get() {
        let calls = Callbacks::pending();
        calls.publish();
        let done = || calls.bind(refused as HttpDoneFn, 0);
        let (helper, serving) = fake_helper(vec![]);
        let cases = [
            ("did not ask", false, Ok(get()), Some(&helper), libc::EACCES),
            ("bad request", true, Err(libc::EINVAL), Some(&helper), libc::EINVAL),
            ("no helper", true, Ok(get()), None, libc::ENOSYS),
        ];
        for (name, allowed, request, with, errno) in cases {
            assert_eq!(Requests::new(allowed).start(with, request, done()), -i64::from(errno), "{name}");
        }
        drop(helper);
        serving.join().unwrap();
    }

    #[test]
    fn a_requests_fields_are_checked_before_anything_starts() {
        unsafe extern "C" fn done(_: usize, _: i64, _: *const HttpAnswer) {}
        let base = HttpGet {
            size: size_of::<HttpGet>() as u32,
            timeout_ms: 4000,
            connect_timeout_ms: 0,
            reserved: 0,
            url: jaxe_mod::Utf8::new("https://example.org/latest"),
            headers: jaxe_mod::Utf8::new("User-Agent: V/1\r\n"),
            body_cap: 65536,
            done: Some(done),
            user: 7,
        };
        // SAFETY: each request lives for its call.
        let read = |r: HttpGet| unsafe { read_request(&r) }.map(|(get, _, user)| (get, user));
        assert_eq!(read(base), Ok((Get::new("https://example.org/latest", "User-Agent: V/1\r\n", 4000, 0, 65536).unwrap(), 7)));
        let refused = [
            ("short size", HttpGet { size: 64, ..base }),
            ("reserved", HttpGet { reserved: 1, ..base }),
            ("no done", HttpGet { done: None, ..base }),
            ("plain http", HttpGet { url: jaxe_mod::Utf8::new("http://example.org/"), ..base }),
            ("no time", HttpGet { timeout_ms: 0, ..base }),
            ("cap past the most", HttpGet { body_cap: HTTP_MOST_BODY + 1, ..base }),
            ("a header line", HttpGet { headers: jaxe_mod::Utf8::new("nonsense"), ..base }),
        ];
        for (name, request) in refused {
            assert_eq!(read(request), Err(libc::EINVAL), "{name}");
        }
        // SAFETY: a null request is refused before any read.
        assert_eq!(unsafe { read_request(std::ptr::null()) }.map(|_| ()), Err(libc::EINVAL));
    }

    #[test]
    fn the_answer_reaches_done_once_and_a_cancelled_or_closed_get_is_never_answered() {
        let calls = Callbacks::pending();
        calls.publish();
        let (tx, rx) = mpsc::channel();
        let heard = Box::new(Heard(tx));
        let done = || calls.bind(self::heard as HttpDoneFn, std::ptr::from_ref(&*heard) as usize);
        let answered = Answer { error: 0, status: 404, flags: host_fetch::TRUNCATED, body: b"{}".to_vec() };
        let (helper, serving) = fake_helper(vec![Some(answered), Some(Answer { error: libc::ETIMEDOUT, status: 0, flags: 0, body: vec![] }), None, None]);
        let requests = Requests::new(true);

        let first = requests.start(Some(&helper), Ok(get()), done());
        assert!(first > 0, "{first}");
        let got = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(got, (first, 0, 404, host_fetch::TRUNCATED, b"{}".to_vec()));
        let second = requests.start(Some(&helper), Ok(get()), done());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), (second, -libc::ETIMEDOUT, 0, 0, vec![]));
        assert!(second > first);

        // Never answered by the helper: cancelling and closing leave done uncalled.
        let third = requests.start(Some(&helper), Ok(get()), done());
        let fourth = requests.start(Some(&helper), Ok(get()), done());
        assert!(third > 0 && fourth > 0);
        requests.cancel(third);
        requests.cancel(third);
        requests.close();
        assert!(requests.gets().live.is_empty());
        assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err());
        // Closed: nothing new starts, even from a mod thread still running.
        assert_eq!(requests.start(Some(&helper), Ok(get()), done()), -i64::from(libc::ECANCELED));
        drop(helper);
        serving.join().unwrap();
    }

    #[test]
    fn cancelling_waits_out_a_running_done_but_done_may_cancel_itself() {
        use std::sync::atomic::AtomicBool;
        struct Slow {
            requests: *const Requests,
            itself: bool,
            entered: Mutex<mpsc::Sender<()>>,
            finished: AtomicBool,
        }
        unsafe extern "C" fn slow(user: usize, handle: i64, _: *const HttpAnswer) {
            // SAFETY: the test passes a live `Slow` whose `requests` outlives the call.
            let slow = unsafe { &*(user as *const Slow) };
            if slow.itself {
                // From inside done: returns at once rather than waiting for itself.
                unsafe { &*slow.requests }.cancel(handle);
            }
            slow.entered.lock().unwrap().send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            slow.finished.store(true, Ordering::SeqCst);
        }
        for itself in [false, true] {
            let calls = Callbacks::pending();
            calls.publish();
            let ok = Answer { error: 0, status: 200, flags: 0, body: vec![] };
            let (helper, serving) = fake_helper(vec![Some(ok)]);
            let requests = Requests::new(true);
            let (tx, rx) = mpsc::channel();
            let state = Slow { requests: &raw const requests, itself, entered: Mutex::new(tx), finished: AtomicBool::new(false) };
            let user = std::ptr::from_ref(&state) as usize;
            let handle = requests.start(Some(&helper), Ok(get()), calls.bind(slow as HttpDoneFn, user));
            assert!(handle > 0);
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            // done is running on its thread: cancelling waits until it returns, even once done
            // has cancelled itself.
            requests.cancel(handle);
            assert!(state.finished.load(Ordering::SeqCst), "cancel returned while done ran (itself: {itself})");
            drop(helper);
            serving.join().unwrap();
        }
    }

    #[test]
    fn a_mod_has_at_most_its_share_of_gets_waiting() {
        let calls = Callbacks::pending();
        calls.publish();
        let (helper, serving) = fake_helper(vec![None; HTTP_MOST_WAITING as usize]);
        let requests = Requests::new(true);
        for _ in 0..HTTP_MOST_WAITING {
            assert!(requests.start(Some(&helper), Ok(get()), calls.bind(refused as HttpDoneFn, 0)) > 0);
        }
        assert_eq!(requests.start(Some(&helper), Ok(get()), calls.bind(refused as HttpDoneFn, 0)), -i64::from(libc::EAGAIN));
        requests.close();
        drop(helper);
        serving.join().unwrap();
    }
}
