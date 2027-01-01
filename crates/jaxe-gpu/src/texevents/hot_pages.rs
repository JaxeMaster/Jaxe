//! Pin only frequently reused, CPU-owned decoded rows. A bounded worker keeps
//! system calls and pressure checks off the cache and submission locks.
use std::sync::{Arc, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_WORKING_SET_QUOTA, GetLastError};
use windows_sys::Win32::System::{
    Memory::{VirtualLock, VirtualUnlock},
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
    Threading::{GetCurrentProcess, GetProcessWorkingSetSize},
};

const MIB: usize = 1 << 20;
const PAGE: usize = 4096;
const PERIOD: Duration = Duration::from_secs(1);

fn cap(raw: Option<&str>) -> usize {
    (match raw.map(str::trim) {
        None => 8,
        Some(s) if s.eq_ignore_ascii_case("auto") => 8,
        Some(s) => s.parse::<usize>().unwrap_or(0).min(64),
    }) * MIB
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

// VirtualLock shares a process-wide quota with other users. The working
// set minimum is an upper bound, not a promise of available pages. Keep
// at least half for overhead and other locks. Never adjust the quota.
fn working_set_minimum() -> Result<usize, u32> {
    let (mut min, mut max) = (0, 0);
    // SAFETY: pseudo-handle for this process and two live outputs.
    if unsafe { GetProcessWorkingSetSize(GetCurrentProcess(), &mut min, &mut max) } == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok(min)
}

fn lock_limit(budget: usize, minimum: usize) -> usize {
    budget.min(minimum / 2) / PAGE * PAGE
}

// After a quota refusal, halve the request for the next period. Keep at
// least a one-page probe available, without displacing existing pins.
fn reduced_limit(live: usize, attempted: usize) -> usize {
    live + (attempted / PAGE / 2).max(1) * PAGE
}

fn run(rx: mpsc::Receiver<Weak<Vec<u8>>>, budget: usize) {
    let mut pins: Vec<Pin> = Vec::new();
    let mut next = Instant::now();
    let mut allow = false;
    let (mut live, mut retained) = (0usize, 0usize);
    let mut limit = 0;
    let mut retry = next;
    let (mut refused, mut acquired, mut partial) = (0u64, 0u64, 0u64);
    let (mut last_error, mut last_refused_bytes) = (0u32, 0usize);
    loop {
        if Instant::now() >= next {
            let minimum = working_set_minimum();
            let ws_min_bytes = minimum.unwrap_or(0);
            let ceiling = lock_limit(budget, ws_min_bytes);
            let now = Instant::now();
            limit = if now >= retry {
                ceiling
            } else {
                limit.min(ceiling)
            };
            allow = limit != 0 && pressure_ok(budget);
            live = 0;
            retained = 0;
            pins.retain(|p| {
                if allow
                    && Arc::strong_count(&p.owner) > 1
                    && p.used.elapsed() < PERIOD * 10
                    && live + p.len <= limit
                {
                    live += p.len;
                    retained += p.owner.capacity();
                    true
                } else {
                    false
                }
            });
            next = now + PERIOD;
            tracing::debug!(
                bytes = live,
                retained_bytes = retained,
                ws_min_bytes,
                ws_error = minimum.err().unwrap_or(0),
                limit_bytes = limit,
                acquired,
                partial,
                refused,
                last_error,
                last_refused_bytes,
                allow,
                "hot CPU texture pages"
            );
        }
        let bytes = match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(v) => v,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return,
        };
        // Queued notices must not keep evicted cache allocations alive.
        let Some(bytes) = bytes.upgrade() else { continue };
        if !allow || Arc::strong_count(&bytes) == 1 {
            continue;
        }
        if let Some(p) = pins.iter_mut().find(|p| Arc::ptr_eq(&p.owner, &bytes)) {
            p.used = Instant::now();
            continue;
        }
        // A partial pin still owns the entire allocation until eviction.
        if bytes.capacity() > budget - retained || live >= limit {
            continue;
        }
        let Some((at, full)) = interior(bytes.as_ptr() as usize, bytes.len()) else {
            continue;
        };
        let len = full.min(limit - live);
        // SAFETY: immutable non-overlapping interior pages. The prefix is
        // page-aligned and owned until the matching unlock in Pin::drop.
        if unsafe { VirtualLock(at as _, len) } != 0 {
            live += len;
            retained += bytes.capacity();
            acquired += 1;
            if acquired == 1 {
                tracing::info!(bytes = len, limit, budget, "first hot BC7 row pin");
            }
            partial += u64::from(len < full);
            pins.push(Pin {
                owner: bytes,
                at,
                len,
                used: Instant::now(),
            });
        } else {
            last_error = unsafe { GetLastError() };
            last_refused_bytes = len;
            refused += 1;
            if last_error == ERROR_WORKING_SET_QUOTA {
                limit = reduced_limit(live, len);
                retry = Instant::now() + PERIOD * 10;
            }
            allow = false;
        }
    }
}

pub(super) fn hit(bytes: &Arc<Vec<u8>>) {
    static TX: OnceLock<Option<mpsc::SyncSender<Weak<Vec<u8>>>>> = OnceLock::new();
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
        let _ = tx.try_send(Arc::downgrade(bytes));
    }
}

#[test]
fn pins_exclude_shared_edges_and_refuse_pressure() {
    assert_eq!(interior(17, 4096), None);
    assert_eq!(interior(17, 8192), Some((4096, 4096)));
    assert_eq!(interior(usize::MAX, 1), None);
    assert_eq!(cap(Some("999")), 64 * MIB);
    assert_eq!(cap(None), 8 * MIB);
    assert_eq!(cap(Some(" Auto ")), 8 * MIB);
    assert_eq!(cap(Some(" 1 ")), MIB);
    for value in ["0", "off", "-1", "invalid"] {
        assert_eq!(cap(Some(value)), 0);
    }
    assert!(safe(35, 4 << 30, MIB));
    assert!(!safe(80, 4 << 30, MIB));
    assert!(!safe(35, 2 << 30, MIB));
}

#[test]
fn process_and_user_limits_round_down_to_whole_pages() {
    assert_eq!(lock_limit(8 * MIB, 204800), 102400);
    assert_eq!(lock_limit(MIB, 8 * MIB), MIB);
    assert_eq!(lock_limit(0, MIB), 0);
    assert_eq!(lock_limit(MIB, 0), 0);
    assert_eq!(lock_limit(MIB, 3 * PAGE - 1), PAGE);
    assert_eq!(reduced_limit(2 * PAGE, 9 * PAGE), 6 * PAGE);
    assert_eq!(reduced_limit(2 * PAGE, PAGE), 3 * PAGE);
}

#[cfg(test)]
fn locked(address: usize) -> bool {
    use windows_sys::Win32::System::ProcessStatus::{
        K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
    };
    let mut page = PSAPI_WORKING_SET_EX_INFORMATION {
        VirtualAddress: address as *mut _,
        ..Default::default()
    };
    // SAFETY: one writable entry for our own live allocation.
    let flags = unsafe {
        assert_ne!(
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                (&mut page as *mut PSAPI_WORKING_SET_EX_INFORMATION).cast(),
                size_of_val(&page) as u32,
            ),
            0
        );
        page.VirtualAttributes.Flags
    };
    // PSAPI_WORKING_SET_EX_BLOCK.Valid and .Locked.
    flags & 1 != 0 && flags & (1 << 22) != 0
}

#[test]
#[ignore = "isolated process with available physical memory"]
fn partial_pins_respect_retained_bytes_and_unlock_on_shutdown() {
    // A pin retains the whole allocation. The worker must reject this
    // candidate even if the requested page range alone would fit.
    let budget = MIB;
    assert!(pressure_ok(budget));
    let large = Arc::new(vec![1; 2 * MIB]);
    let small = Arc::new(vec![2; 65536]);
    let first = |b: &[u8]| interior(b.as_ptr() as usize, b.len()).unwrap().0;
    assert!(!locked(first(&large)));
    assert!(!locked(first(&small)));
    let (tx, rx) = mpsc::sync_channel(2);
    let worker = std::thread::spawn(move || run(rx, budget));
    tx.send(Arc::downgrade(&large)).unwrap();
    tx.send(Arc::downgrade(&small)).unwrap();
    let until = Instant::now() + PERIOD * 3;
    while !locked(first(&small)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(locked(first(&small)));
    assert!(!locked(first(&large)));
    drop(tx);
    worker.join().unwrap();
    assert!(!locked(first(&small)));
    assert_eq!(Arc::strong_count(&small), 1);
    assert_eq!(Arc::strong_count(&large), 1);
}

#[test]
#[ignore = "isolated process with Auto or JAXE_HOT_RAM_MB=8 and available physical memory"]
fn frequent_bc7_hits_lock_interior_pages_and_eviction_releases_ownership() {
    use super::{ReadyKey, ReadyRows, bc7_handle_shape};
    assert_eq!(
        cap(std::env::var("JAXE_HOT_RAM_MB").ok().as_deref()),
        8 * MIB
    );
    assert!(pressure_ok(8 * MIB));
    let shape = bc7_handle_shape(1, 1);
    let bytes = Arc::new(vec![0x5a; MIB]);
    let key = || {
        ReadyKey::new(
            blake3::hash(&[0x5a]),
            &shape.layout,
            shape.desc,
            1,
            1,
            1,
            vec![],
            &[],
        )
    };
    let minimum = working_set_minimum().unwrap();
    let (at, full) = interior(bytes.as_ptr() as usize, bytes.len()).unwrap();
    let limit = lock_limit(8 * MIB, minimum).min(full);
    assert!(limit >= PAGE);
    let mut rows = ReadyRows::default();
    rows.insert(key(), bytes.clone());
    let rows = std::sync::Mutex::new(rows);
    for _ in 0..3 {
        assert!(Arc::ptr_eq(&ReadyRows::shared_hit(&rows, &key(), MIB).unwrap(), &bytes));
    }
    assert!(!locked(at));
    assert!(Arc::ptr_eq(&ReadyRows::shared_hit(&rows, &key(), MIB).unwrap(), &bytes));
    let until = Instant::now() + PERIOD * 3;
    while !locked(at) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(locked(at), "hot allocation received no backing");
    assert!(locked(at + limit - PAGE));
    if limit < full {
        assert!(!locked(at + limit));
    }
    assert!(bytes.iter().all(|b| *b == 0x5a));
    assert_eq!(working_set_minimum().unwrap(), minimum);
    eprintln!("minimum={minimum} interior={full} pinned={limit}");

    let owner = Arc::downgrade(&bytes);
    drop(bytes);
    drop(rows);
    let until = Instant::now() + PERIOD * 3;
    while owner.strong_count() != 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(owner.strong_count(), 0);
}
