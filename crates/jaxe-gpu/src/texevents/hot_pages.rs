//! Pin only frequently reused, CPU-owned decoded rows. A bounded worker keeps
//! system calls and pressure checks off the cache and submission locks.
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::{
    Memory::{VirtualLock, VirtualUnlock},
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
};

const MIB: usize = 1 << 20;
const PAGE: usize = 4096;
const PERIOD: Duration = Duration::from_secs(1);

fn cap(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(64)
        * MIB
}

fn interior(start: usize, len: usize) -> Option<(usize, usize)> {
    let end = start.checked_add(len)? & !(PAGE - 1);
    let at = start.checked_next_multiple_of(PAGE)?;
    (at < end).then(|| (at, end - at))
}

fn safe(load: u32, free: u64, budget: usize) -> bool {
    budget != 0 && load < 80 && free >= (2048 * MIB + budget) as u64
}

fn pressure_ok(budget: usize) -> bool {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: sized writable local structure.
    unsafe { GlobalMemoryStatusEx(&mut m) != 0 && safe(m.dwMemoryLoad, m.ullAvailPhys, budget) }
}

struct Pin {
    owner: Arc<Vec<u8>>,
    at: usize,
    len: usize,
    used: Instant,
}

impl Drop for Pin {
    fn drop(&mut self) {
        // SAFETY: exactly the pages locked successfully, still owned here.
        unsafe {
            VirtualUnlock(self.at as _, self.len);
        }
    }
}

fn run(rx: mpsc::Receiver<Arc<Vec<u8>>>, budget: usize) {
    let mut pins: Vec<Pin> = Vec::new();
    let mut next = Instant::now();
    let mut allow = false;
    let mut refused = 0u64;
    loop {
        if Instant::now() >= next {
            allow = pressure_ok(budget);
            pins.retain(|p| {
                allow && Arc::strong_count(&p.owner) > 1 && p.used.elapsed() < PERIOD * 10
            });
            next = Instant::now() + PERIOD;
            tracing::debug!(
                bytes = pins.iter().map(|p| p.len).sum::<usize>(),
                refused,
                allow,
                "hot CPU texture pages"
            );
        }
        let bytes = match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return,
        };
        if !allow || Arc::strong_count(&bytes) == 1 {
            continue;
        }
        if let Some(p) = pins.iter_mut().find(|p| Arc::ptr_eq(&p.owner, &bytes)) {
            p.used = Instant::now();
            continue;
        }
        let Some((at, len)) = interior(bytes.as_ptr() as usize, bytes.len()) else {
            continue;
        };
        if len + pins.iter().map(|p| p.len).sum::<usize>() > budget {
            continue;
        }
        // SAFETY: immutable non-overlapping interior pages. Never raise process quota.
        if unsafe { VirtualLock(at as _, len) } != 0 {
            pins.push(Pin {
                owner: bytes,
                at,
                len,
                used: Instant::now(),
            });
        } else {
            refused += 1;
            allow = false;
        }
    }
}

pub(super) fn hit(bytes: &Arc<Vec<u8>>) {
    static TX: OnceLock<Option<mpsc::SyncSender<Arc<Vec<u8>>>>> = OnceLock::new();
    if let Some(tx) = TX.get_or_init(|| {
        let budget = cap(std::env::var("JAXE_HOT_RAM_MB").ok().as_deref());
        if budget == 0 {
            return None;
        }
        let (tx, rx) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("jaxe hot rows".into())
            .spawn(move || run(rx, budget))
            .ok()?;
        Some(tx)
    }) {
        let _ = tx.try_send(bytes.clone());
    }
}

#[test]
fn pins_exclude_shared_edges_and_refuse_pressure() {
    assert_eq!(interior(17, 4096), None);
    assert_eq!(interior(17, 8192), Some((4096, 4096)));
    assert_eq!(interior(usize::MAX, 1), None);
    assert_eq!(cap(Some("999")), 64 * MIB);
    assert_eq!(cap(None), 0);
    assert!(safe(35, 4 << 30, MIB));
    assert!(!safe(80, 4 << 30, MIB));
    assert!(!safe(35, 2 << 30, MIB));
}
