//! The host network table (ABI v1.6): listeners on the machine's own loopback, made by
//! [`jaxe_linux::host_sockets`]'s helper, which [`start`] starts before the title cuts its
//! network, and only when a mod to load says `network = true` in its `mod.toml`.

use std::os::fd::{AsRawFd, IntoRawFd, RawFd};
use std::sync::{Mutex, OnceLock};

use jaxe_linux::host_sockets::HostSockets;

static HELPER: OnceLock<Option<HostSockets>> = OnceLock::new();

/// Starts the helper. Once; a helper that cannot start leaves listening answering `-ENOSYS`.
pub(super) fn start() {
    HELPER.get_or_init(|| match HostSockets::start() {
        Ok(helper) => Some(helper),
        Err(why) => {
            tracing::warn!("mods: no listeners on the machine's loopback for mods: {why}");
            None
        }
    });
}

pub(super) fn helper() -> Option<&'static HostSockets> {
    HELPER.get()?.as_ref()
}

/// A mod's listeners, closed when it closes.
pub(super) struct Listeners {
    /// Its `mod.toml` says `network = true`.
    allowed: bool,
    /// Each descriptor given with the socket it was, so one the mod closed and whose number came
    /// back for something else is left alone.
    open: Mutex<Vec<(RawFd, Identity)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
}

fn identity(fd: RawFd) -> Option<Identity> {
    // SAFETY: zeroed `stat` is valid; `fstat` fills it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fstat` only reads the descriptor table.
    (unsafe { libc::fstat(fd, &mut st) } == 0).then_some(Identity { dev: st.st_dev, ino: st.st_ino })
}

impl Listeners {
    pub(super) fn new(allowed: bool) -> Self {
        Self { allowed, open: Mutex::new(Vec::new()) }
    }

    /// The descriptor of a listener on the machine's 127.0.0.1:`port`, or `-errno`.
    fn listen(&self, helper: Option<&HostSockets>, port: u16, backlog: u32, out_port: *mut u16) -> i32 {
        if backlog > i32::MAX as u32 || !out_port.is_aligned() {
            return -libc::EINVAL;
        }
        if !self.allowed {
            return -libc::EACCES;
        }
        let Some(helper) = helper else {
            return -libc::ENOSYS;
        };
        let (fd, bound) = match helper.listen(port, backlog) {
            Ok(made) => made,
            Err(e) => return -e.raw_os_error().unwrap_or(libc::EIO),
        };
        let Some(id) = identity(fd.as_raw_fd()) else {
            return -libc::EIO;
        };
        let raw = fd.into_raw_fd();
        self.open.lock().unwrap_or_else(|e| e.into_inner()).push((raw, id));
        if !out_port.is_null() {
            // SAFETY: the mod lends an aligned `u16` for the call.
            unsafe { out_port.write(bound) };
        }
        raw
    }

    /// Closes every listener the mod still holds.
    pub(super) fn close(&self) {
        let open = std::mem::take(&mut *self.open.lock().unwrap_or_else(|e| e.into_inner()));
        for (fd, id) in open {
            if identity(fd) == Some(id) {
                // SAFETY: the descriptor is still the socket Jaxe gave the mod.
                unsafe { libc::close(fd) };
            }
        }
    }
}

pub(super) unsafe extern "C" fn listen_host_loopback_ffi(
    ctx: usize,
    port: u16,
    backlog: u32,
    out_port: *mut u16,
) -> i32 {
    // SAFETY: `ctx` is the mod's own context, as the host gave it.
    let Some(c) = (unsafe { super::mod_ctx(ctx) }) else {
        return -libc::EINVAL;
    };
    c.host_net.listen(helper(), port, backlog, out_port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::os::fd::FromRawFd;

    fn helper_over_pair() -> (HostSockets, std::thread::JoinHandle<()>) {
        let [ours, theirs] = jaxe_linux::programs::socket_pair().unwrap();
        let serving = std::thread::spawn(move || jaxe_linux::host_sockets::serve_on(theirs.as_raw_fd()));
        (HostSockets::over(ours), serving)
    }

    #[test]
    fn a_listener_is_given_only_to_a_mod_that_asked_and_only_with_a_helper() {
        let (helper, serving) = helper_over_pair();
        let mut port = 0u16;
        let cases = [
            ("did not ask", false, Some(&helper), 1, -libc::EACCES),
            ("no helper", true, None, 1, -libc::ENOSYS),
            ("a backlog past int", true, Some(&helper), u32::MAX, -libc::EINVAL),
        ];
        for (name, allowed, with, backlog, want) in cases {
            let listeners = Listeners::new(allowed);
            assert_eq!(listeners.listen(with, 0, backlog, &mut port), want, "{name}");
        }
        let misaligned = (std::ptr::from_mut(&mut [0u16; 2]) as usize + 1) as *mut u16;
        assert_eq!(Listeners::new(true).listen(Some(&helper), 0, 1, misaligned), -libc::EINVAL);

        let listeners = Listeners::new(true);
        let fd = listeners.listen(Some(&helper), 0, 4, &mut port);
        assert!(fd >= 0, "{fd}");
        assert_ne!(port, 0);
        // SAFETY: a descriptor call on the socket just given.
        assert_ne!(unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_NONBLOCK, 0);
        assert_eq!(jaxe_linux::host_sockets::local_port(fd).unwrap(), port);
        // A connection waiting in the listener's queue, never accepted.
        let mut waiting = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        waiting.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();

        // Closing the mod closes its listener, which resets what waits in its queue. (Connecting to
        // the port again would race other tests that bind free ports.)
        listeners.close();
        let mut byte = [0u8; 1];
        match std::io::Read::read(&mut waiting, &mut byte) {
            Ok(0) => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("the listener is still open: {other:?}"),
        }
        drop(helper);
        serving.join().unwrap();
    }

    #[test]
    fn closing_leaves_a_descriptor_that_is_no_longer_the_mods_listener() {
        let (helper, serving) = helper_over_pair();
        let listeners = Listeners::new(true);
        let fd = listeners.listen(Some(&helper), 0, 1, std::ptr::null_mut());
        assert!(fd >= 0, "{fd}");
        // The mod's number now holds another socket.
        let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        // SAFETY: both descriptors belong to this test.
        assert_eq!(unsafe { libc::dup2(other.as_raw_fd(), fd) }, fd);
        listeners.close();
        // SAFETY: a descriptor call on this test's own number.
        assert!(unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0, "left open");
        // SAFETY: the test owns the duplicate.
        drop(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
        drop(helper);
        serving.join().unwrap();
    }
}
