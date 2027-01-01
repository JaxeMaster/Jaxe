use super::*;
use std::cell::{Cell, RefCell};

const ARG: u32 = 0xff00_9977;

#[repr(C)]
struct Entity {
    prefix: [u8; 40],
    component: usize,
    kind: u8,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Entry {
    entity: usize,
    reserved: u32,
    flags: u32,
    packed: u64,
    extra: u64,
}

const _: () = assert!(size_of::<Entry>() == dispatch::STRIDE);

type Seen = (usize, usize, u64, u64);
thread_local! {
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
    static TABLE: Cell<usize> = const { Cell::new(0) };
    static LOCKS: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "system" fn record(component: *mut u8, entity: *mut u8, arg: u64, payload: u64) {
    SEEN.with_borrow_mut(|v| v.push((component as usize, entity as usize, arg, payload)));
}

fn take() -> Vec<Seen> {
    SEEN.take()
}

// Independent stand-in for the native single-item claim and terminal
// increment. It deliberately accepts records rejected by the fast path.
unsafe extern "system" fn single(queue: *const Queue) {
    let queue = unsafe { &*queue };
    loop {
        LOCKS.set(LOCKS.get() + 1);
        let i = queue.next.fetch_add(1, Relaxed);
        if i >= queue.end {
            return;
        }
        let entry = unsafe { (TABLE.get() as *const Entry).add(i as usize).read() };
        let entity = unsafe { &*(entry.entity as *const Entity) };
        unsafe {
            record(
                entity.component as *mut u8,
                entry.entity as *mut u8,
                ARG.into(),
                entry.packed >> 8,
            )
        };
    }
}

fn fixture(count: usize, test: impl FnOnce(Runtime, &mut [Entry])) {
    let target = record as *const () as usize;
    let vt = [0usize, 0, target];
    let component = vt.as_ptr();
    let entities: Vec<_> = (0..3)
        .map(|i| Entity {
            prefix: [0; 40],
            component: ptr::addr_of!(component) as usize,
            kind: 2 + i,
        })
        .collect();
    let mut entries: Vec<_> = (0..count)
        .map(|i| Entry {
            entity: ptr::addr_of!(entities[i % 3]) as usize,
            reserved: 0,
            flags: 3,
            packed: 0xfedc_ba00_0000_00a5 | ((i as u64) << 8),
            extra: 0,
        })
        .collect();
    let table_ptr = entries.as_mut_ptr() as usize;
    let arg = ARG;
    let mut sites = table();
    sites.drain = single as *const () as usize;
    sites.entries = table_ptr;
    sites.entries_ptr = ptr::addr_of!(table_ptr) as usize;
    sites.worker_argument = ptr::addr_of!(arg) as usize;
    sites.entry_count = count as u32;
    sites.text_start = target;
    sites.text_end = target + 1;
    test(Runtime { base: 0, sites }, &mut entries);
}

fn queue(start: u32, end: u32) -> Queue {
    Queue {
        next: AtomicU32::new(start),
        end,
    }
}

fn run(rt: &Runtime, q: &Queue) -> (Vec<Seen>, u32) {
    TABLE.set(rt.sites.entries);
    LOCKS.set(0);
    unsafe { worker_in(rt, q) };
    (take(), LOCKS.get())
}

#[test]
fn direct_dispatch_preserves_arguments_and_only_the_native_tail_uses_single_claims() {
    fixture(513, |rt, _| {
        for (start, end) in [(0, 0), (3, 34), (3, 35), (7, 513)] {
            TABLE.set(rt.sites.entries);
            LOCKS.set(0);
            let old = queue(start, end);
            drain_batches(&old, |q| unsafe { single(q) });
            let expected = take();
            let old_locks = LOCKS.get();
            let new = queue(start, end);
            let (seen, locks) = run(&rt, &new);
            assert_eq!(seen, expected);
            assert_eq!(new.next.load(Relaxed), end + 1);
            if end - start >= 32 {
                assert!(locks <= 32 && locks < old_locks);
            } else {
                assert_eq!(locks, old_locks);
            }
        }
    });
}

#[test]
fn unknown_entry_returns_only_the_unprocessed_suffix_to_native() {
    fixture(512, |mut rt, entries| {
        let (expected, normal) = run(&rt, &queue(0, 512));
        entries[2].flags = 2;
        let (seen, locks) = run(&rt, &queue(0, 512));
        assert_eq!(seen, expected);
        assert_eq!(locks, normal + 6 + 1); // suffix of first eight plus terminal
        entries[2].flags = 1;
        rt.sites.text_end -= 1;
        let (seen, locks) = run(&rt, &queue(0, 512));
        assert_eq!(seen, expected);
        assert!(locks > 512);
        rt.sites.text_end += 1;
        let mut count = 0;
        rt.sites.entry_count = 7;
        assert_eq!(
            unsafe { dispatch::claimed(&rt, &queue(1, 8), |_| count += 1) },
            1
        );
        rt.sites.entry_count = 512;
        rt.sites.entries += 32;
        assert_eq!(
            unsafe { dispatch::claimed(&rt, &queue(1, 8), |_| count += 1) },
            1
        );
        assert_eq!(count, 0);
    });
}

#[test]
fn mixed_native_and_direct_workers_drain_each_index_once_under_contention() {
    fixture(8195, |rt, entries| {
        for entry in entries.iter_mut().step_by(19) {
            entry.flags = 0;
        }
        let q = queue(7, 8195);
        let barrier = std::sync::Barrier::new(8);
        let mut seen = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        run(&rt, &q).0
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(q.next.load(Relaxed), 8195 + 8);
        seen.sort_unstable_by_key(|row| row.3);
        assert_eq!(seen.len(), entries.len() - 7);
        for (row, entry) in seen.iter().zip(&entries[7..]) {
            assert_eq!(
                (row.1, row.2, row.3),
                (entry.entity, ARG.into(), entry.packed >> 8)
            );
        }
    });
}

#[cfg(feature = "bench")]
#[test]
fn sampled_batch_preserves_each_callback_and_counts_all_three_kinds() {
    fixture(8, |rt, _| {
        let q = queue(0, 8);
        let before = profile::worker_counts();
        let end = unsafe { profile::batch(&rt, &q) };
        assert_eq!(end, 8);
        let seen = take();
        assert_eq!(seen, run(&rt, &queue(0, 8)).0);
        for ((new, old), n) in profile::worker_counts()
            .into_iter()
            .zip(before)
            .zip([3, 3, 2, 1])
        {
            assert!(new >= old + n);
        }
    });
}

// The verified original routine reads only two globals, the queue and
// these synthetic records. Exercise its real ABI without starting the title.
// SAFETY: unstarted, private mapping with a matched drain and writable data.
pub(super) unsafe fn compare_with_original(rt: &Runtime) {
    fixture(513, |mut copy, entries| unsafe {
        let s = rt.sites;
        let table_ptr = (rt.base + s.entries_ptr) as *mut usize;
        let argument = (rt.base + s.worker_argument) as *mut u32;
        let old_ptr = table_ptr.replace(entries.as_ptr() as usize);
        let old_arg = argument.replace(ARG);
        let native: unsafe extern "system" fn(*const Queue) =
            std::mem::transmute(rt.base + s.drain);
        copy.sites.drain = rt.base + s.drain;
        copy.sites.entries_ptr = table_ptr as usize;
        copy.sites.worker_argument = argument as usize;
        let original = queue(7, 513);
        native(&original);
        let expected = take();
        let candidate = queue(7, 513);
        worker_in(&copy, &candidate);
        let actual = take();
        table_ptr.write(old_ptr);
        argument.write(old_arg);
        assert_eq!(expected.len(), 506);
        assert_eq!(actual, expected);
        assert_eq!(candidate.next.load(Relaxed), original.next.load(Relaxed));
    });
}
